"""Checks that every call of the rules knows the newest facing of a player, although a turn waits in the Host.

A turn is a packet that changes only the facing. A stop before it is the sample that it waits behind. The
observer reads each turn from the wire, so a check goes on as soon as the Host has relayed it."""

import math
import struct
import time

from headless import cast, creates, destroys, out_of_range, packed_guid
from spell_source import spell_maker
from unit_bench import DURATION, parse_metrics, total

STOP, TURN = 0xb7, 0xda
EAST, NORTH, WEST = 0, math.pi / 2, math.pi
CAST, CAST_RESULT, REFUSED = 0x12e, 0x130, 2
NOT_IN_FRONT, NOT_BEHIND = 0x7c, 0x33
FACE_TARGET, BEHIND_TARGET, CONE_OF_ENEMIES = 0x80, 0x40, 18
FACING_SPELL, BEHIND_SPELL, CONE_SPELL, CONFUSING_SPELL = 5099601, 5099602, 5099603, 5099604
ATTACK_SWING, ATTACK_STOP, SWING, OUT_OF_REACH, BAD_FACING = 0x141, 0x142, 0x14a, 0x145, 0x146
TRADE, TRADE_STATUS = 0x116, 0x120
LOGOUT, LOGGED_OUT = 0x4b, 0x4d
FOR_PVP = 0x1000
STEALTH = 1784
WOLF, BOAR, TAME_BEAST = 51000, 51006, 50300
# A sample is at most 1 s old and 4 yd away when a turn waits behind it.
STEP_YD = 3
Y = -3000


class Player:
    """A Character that stands on the line y = Y and turns there."""

    def __init__(self, host, name, x, **options):
        self.host, self.x = host, x
        self.world = host.enter_world(name, at=(0, x, Y, 0), **options)
        self.guid = self.world.guid
        self.clock = 1000

    def move(self, opcode, facing, x):
        self.clock += 500
        self.x = self.x if x is None else x
        self.world.send(opcode, struct.pack('<IIffffI', 0, self.clock, self.x, Y, 0, facing, 0))

    def stands(self, facing, x=None):
        """Brings the rules this place and facing in a call of its own."""
        self.move(STOP, facing, x)
        self.world.collect()
        assert self.stored() == (self.x, near(facing)), (self.stored(), self.x, facing)

    def turns(self, facing, observer, x=None):
        """Turns, and returns when the observer has seen it. No call of this player follows."""
        self.move(TURN, facing, x)
        body = observer.awaits(lambda opcode, body: opcode == TURN and packed_guid(body) == self.guid)
        assert struct.unpack_from('<f', body, len(body) - 8)[0] == near(facing), body.hex()

    def awaits(self, matches):
        """Reads up to the packet that matches and sends nothing, because a ping is a call too."""
        while True:
            opcode, body = self.world.read()
            if matches(opcode, body):
                return body

    def casts(self, spell, target):
        """Casts at once. Returns None, or the reason of the refusal."""
        self.world.send(CAST, cast(spell, target))
        body = self.awaits(lambda opcode, body: opcode == CAST_RESULT and body[:4] == struct.pack('<I', spell))
        return body[5] if body[4] == REFUSED else None

    def stored(self):
        return tuple(self.host.rows(f'SELECT x, orientation FROM game_world_entity WHERE guid = {self.guid}')[0])

    def saved_facing(self):
        return self.host.rows(f'SELECT orientation FROM game_character WHERE guid = {self.guid}')[0][0]

    def may_wait(self):
        """The Motion Permit, which says whether a turn waits; None without one."""
        rows = self.host.rows('SELECT turns_wait FROM game_native_motion_permit '
                              f'WHERE character_guid = {self.guid}')
        return rows[0][0] if rows else None

    def teleports(self, x, facing):
        self.x = x
        self.host.call('debug_teleport', [self.guid, 0, x, Y, 0, facing])
        self.world.collect()


class near(float):
    """A coordinate that went through an f32 and through the text of an SQL answer."""

    __hash__ = float.__hash__

    def __eq__(self, other):
        return math.isclose(self, other, abs_tol=1e-3)


def some_call(host):
    """A call that has nothing to do with any player."""
    host.call('debug_sweep_slice_lens')


def check_waiting_turns(host):
    turner, observer = Player(host, 'Turner', 0), Player(host, 'Observer', 10)
    assert turner.may_wait() and observer.may_wait()
    for scene in (a_turn_waits_for_the_next_call, a_newer_facing_stays, two_players_turn, a_call_that_fails,
                  a_cast_at_once, a_cast_from_behind, a_place_at_once, a_hidden_player, a_swing_and_a_cone,
                  a_confused_player, a_hunter_with_a_pet, a_chased_player, a_departure):
        started = time.monotonic()
        turner.teleports(0, EAST)
        observer.teleports(10, EAST)
        for player in (turner, observer):
            player.stands(EAST)
        scene(host, turner, observer)
        print(f'  PASS {scene.__name__} ({time.monotonic() - started:.1f}s)', flush=True)


def a_turn_waits_for_the_next_call(host, turner, observer):
    database = host.identity()['__identity__'].removeprefix('0x').lower()

    def calls():
        samples = parse_metrics(host.request('/v1/metrics').decode())
        return total(samples, f'{DURATION}_count', database, reducer='native_world_motion')

    before = calls()
    for step in range(1, 21):
        turner.turns(step / 10, observer)
    called = calls() - before
    assert called < 10, called
    some_call(host)
    assert turner.stored() == (0, near(2)), turner.stored()


def a_newer_facing_stays(host, turner, observer):
    turner.turns(WEST, observer)
    turner.turns(NORTH, observer)
    some_call(host)
    assert turner.stored()[1] == near(NORTH), turner.stored()
    # The stop is newer than the turn, so no later call may bring the turn back.
    turner.turns(WEST, observer)
    turner.stands(EAST)
    some_call(host)
    assert turner.stored()[1] == near(EAST), turner.stored()
    turner.turns(WEST, observer)
    turner.teleports(1, NORTH)
    assert turner.stored() == (1, near(NORTH)), turner.stored()


def two_players_turn(host, turner, observer):
    turner.turns(WEST, observer)
    observer.turns(NORTH, turner)
    some_call(host)
    assert turner.stored()[1] == near(WEST) and observer.stored()[1] == near(NORTH), (turner.stored(), observer.stored())


def a_call_that_fails(host, turner, observer):
    turner.turns(WEST, observer)
    try:
        host.call('debug_teleport', [(1 << 63) - 1, 0, 0, 0, 0, 0])
    except RuntimeError:
        pass
    else:
        raise AssertionError('a Character that does not exist was teleported')
    some_call(host)
    assert turner.stored()[1] == near(WEST), turner.stored()


def a_cast_at_once(host, turner, observer):
    learns(host, turner, FACING_SPELL, flags=FACE_TARGET, range_yd=30)
    for facing, answer in ((WEST, NOT_IN_FRONT), (EAST, None), (WEST, NOT_IN_FRONT)):
        turner.turns(facing, observer)
        assert turner.casts(FACING_SPELL, observer.guid) == answer, (facing, answer)


def a_cast_from_behind(host, turner, observer):
    """The turned player is the target here, so its facing reaches the rules in the call of another one."""
    learns(host, observer, BEHIND_SPELL, flags=BEHIND_TARGET, range_yd=30)
    for facing, answer in ((WEST, None), (EAST, NOT_BEHIND), (WEST, None)):
        turner.turns(facing, observer)
        assert observer.casts(BEHIND_SPELL, turner.guid) == answer, (facing, answer)


def a_place_at_once(host, turner, observer):
    """A request goes by the place that the player's last turn named, because its client does so."""
    begins = struct.pack('<IQ', 1, turner.guid)
    for sample, place, reaches in ((-3, -0.5, True), (-0.5, -3, False)):
        turner.stands(EAST, x=sample)
        turner.turns(NORTH, observer, x=place)
        # It takes the facing only.
        some_call(host)
        assert turner.stored() == (sample, near(NORTH)), turner.stored()
        turner.world.send(TRADE, struct.pack('<Q', observer.guid))
        answer, proposal = turner.world.collect(), observer.world.collect()
        assert ((TRADE_STATUS, begins) in proposal) == reaches, (place, proposal, answer)
        assert turner.stored() == (place, near(NORTH)), turner.stored()
        turner.world.send(0x11c)
        turner.world.collect()
        observer.world.collect()


def a_hidden_player(host, turner, observer):
    hidden = Player(host, 'Hidden', 100)
    try:
        host.call('debug_force_cast', [hidden.guid, STEALTH])
        turner.world.collect()
        assert turner.may_wait(), 'a hidden player far away ends the wait'
        # It comes while a turn waits. It stands in front of that turn, and behind the last sample.
        turner.stands(WEST)
        turner.turns(EAST, observer)
        hidden.teleports(5, EAST)
        turner.awaits(lambda opcode, body: hidden.guid in creates([(opcode, body)]))
        assert turner.may_wait() is False
        for facing, shown in ((WEST, False), (EAST, True), (WEST, False)):
            turner.turns(facing, observer)
            change = creates if shown else lambda packets: destroys(packets) + out_of_range(packets)
            turner.awaits(lambda opcode, body: hidden.guid in change([(opcode, body)]))
        hidden.teleports(100, EAST)
        turner.stands(EAST)
        assert turner.may_wait(), 'the turns of the player still matter to nobody'
    finally:
        hidden.world.close()


def a_swing_and_a_cone(host, turner, observer):
    make_enemies(host, turner, observer)
    observer.teleports(3, EAST)
    turner.stands(EAST)
    learns(host, turner, CONE_SPELL, kind=0xa0, is_negative='true', cast_time_ms=1500)
    host.sql(f'UPDATE game_spell_effect SET target = {CONE_OF_ENEMIES}, radius_yd = 10, p0_kind = 1, p0 = 2 '
             f'WHERE spell_id = {CONE_SPELL}')
    pending = f'SELECT scheduled_id FROM game_pending_cast WHERE caster_guid = {turner.guid}'
    # A timer ends the cast, so the turn reaches the rules in a call that no player made.
    for start, end, hits in ((EAST, WEST, 0), (WEST, EAST, 1)):
        turner.stands(start)
        turner.world.send(CAST, cast(CONE_SPELL))
        turner.world.collect()
        assert host.rows(pending), 'the cast did not start'
        turner.stands(start)
        turner.turns(end, observer)
        host.wait_until(lambda: not host.rows(pending), 'the cast did not end')
        assert len(host.rows(f'SELECT id FROM game_aura WHERE spell_id = {CONE_SPELL}')) == hits, (start, end)

    turner.stands(EAST)
    turner.world.send(ATTACK_SWING, struct.pack('<Q', observer.guid))
    seen = lambda wanted: turner.awaits(lambda opcode, body: opcode == wanted and (
        opcode != SWING or packed_guid(body[4:]) == turner.guid))
    seen(SWING)
    assert turner.may_wait(), 'a player who fights another one lost the Motion Permit'
    turner.turns(WEST, observer)
    seen(BAD_FACING)
    turner.stands(EAST)
    seen(SWING)
    # A swing goes by the place too, so the rules get the whole turn of a fighter.
    turner.turns(EAST, observer, x=-STEP_YD - 0.5)
    seen(OUT_OF_REACH)
    turner.world.send(ATTACK_STOP)
    turner.world.collect()


def a_confused_player(host, turner, observer):
    """The server moves a confused player, so no request may bring back the place of an earlier turn."""
    spell_maker(host)(spell_id=CONFUSING_SPELL, kind=0xb0, duration_ms=2000, is_negative='true')
    host.sql(f'UPDATE game_spell_effect SET p0_kind = 3, p0 = 4, p1 = 5 WHERE spell_id = {CONFUSING_SPELL}')
    place = lambda: tuple(host.rows(f'SELECT x, y FROM game_world_entity WHERE guid = {turner.guid}')[0])
    led = lambda: host.rows(f'SELECT guid FROM game_creature_spline WHERE guid = {turner.guid}')
    for asks_while_confused in (True, False):
        turner.teleports(0, EAST)
        turner.stands(EAST)
        turner.turns(NORTH, observer, x=1)
        host.call('debug_force_cast_at', [observer.guid, CONFUSING_SPELL, turner.guid])
        if asks_while_confused:
            # The ping is a request of this player.
            turner.world.collect()
            assert place() != (1, Y), 'the turn moved a confused player'
        host.wait_until(lambda: turner.may_wait() is None, 'the player is not confused')
        host.wait_until(lambda: turner.may_wait() is not None and not led(), 'the player stays confused')
        walked = place()
        assert math.dist(walked, (0, Y)) > 0.01, walked
        turner.world.collect()
        assert place() == walked, (place(), walked)


def a_hunter_with_a_pet(host, turner, observer):
    hunter = Player(host, 'Hunter', 20, race=3, cls=3)
    host.call('debug_set_level', [hunter.guid, 60])
    host.restore('game_creature_template', f'entry = {BOAR}', 'creature_type', 'type_flags', 'creature_family', 'level')
    host.sql(f'UPDATE game_creature_template SET creature_type = 1, type_flags = 1, creature_family = 5, level = 5 WHERE entry = {BOAR}')
    host.call('debug_force_cast_at', [hunter.guid, TAME_BEAST, spawned(host, hunter, BOAR, 3)])
    host.wait_until(lambda: host.rows(f'SELECT live_pet_guid FROM game_hunter_pet_protocol WHERE owner_guid = {hunter.guid}'),
                    'the boar was not tamed')
    hunter.world.collect()
    observer.world.collect()
    hunter.stands(EAST)
    assert hunter.may_wait()
    # Its pet follows the place and the facing of the hunter.
    hunter.turns(WEST, observer, x=20 + STEP_YD)
    some_call(host)
    assert hunter.stored() == (20 + STEP_YD, near(WEST)), hunter.stored()
    hunter.world.close()


def a_chased_player(host, turner, observer):
    """Whoever a creature chases has no Motion Permit, so each packet is a call."""
    wolf = spawned(host, turner, WOLF, 4)
    turner.world.send(ATTACK_SWING, struct.pack('<Q', wolf))
    host.wait_until(lambda: turner.may_wait() is None, 'the wolf does not fight back')
    turner.world.collect()
    turner.move(TURN, NORTH, STEP_YD)
    host.wait_until(lambda: turner.stored() == (STEP_YD, near(NORTH)), 'the turn did not arrive')
    turner.world.send(ATTACK_STOP)
    host.call('debug_set_health', [wolf, 0])
    turner.world.collect()


def a_departure(host, turner, observer):
    leaver, dropped = Player(host, 'Leaver', 4), Player(host, 'Dropped', 6)
    # A step would end the rest that lets others leave at once.
    host.restore('game_native_world_settings', 'id = 0', 'instant_logout')
    host.sql('UPDATE game_native_world_settings SET instant_logout = 0 WHERE id = 0')
    for player in (leaver, dropped):
        player.stands(EAST)
        player.turns(NORTH, observer)
    leaver.world.send(LOGOUT)
    leaver.awaits(lambda opcode, body: opcode == LOGGED_OUT)
    dropped.world.close()
    for player in (leaver, dropped):
        host.wait_until(lambda: not host.rows(f'SELECT guid FROM game_world_entity WHERE guid = {player.guid}'),
                        'the Character stayed in the world')
        assert player.saved_facing() == near(NORTH), player.saved_facing()


def learns(host, player, spell, **fields):
    spell_maker(host)(spell_id=spell, **fields)
    host.call('debug_learn_spell', [player.guid, spell])
    player.world.collect()


def spawned(host, player, entry, distance):
    query = f'SELECT guid FROM game_world_entity WHERE entry = {entry}'
    before = host.rows(query)
    host.call('debug_spawn_at_feet', [player.guid, entry, distance])
    [[guid]] = [row for row in host.rows(query) if row not in before]
    return guid


def make_enemies(host, *players):
    """Two players of two sides, both flagged for PvP."""
    for player, (faction, group, enemy) in zip(players, ((50908, 1, 2), (50909, 2, 1))):
        host.restore('game_faction_template', f'id = {faction}')
        host.sql(f'DELETE FROM game_faction_template WHERE id = {faction}')
        host.sql('INSERT INTO game_faction_template (id,faction,faction_group,friend_group,enemy_group,'
                 'enemy_0,enemy_1,enemy_2,enemy_3,friend_0,friend_1,friend_2,friend_3) '
                 f'VALUES ({faction},{faction},{group},{group},{enemy},0,0,0,0,0,0,0,0)')
        [[flags]] = host.rows(f'SELECT unit_flags FROM game_world_entity WHERE guid = {player.guid}')
        host.sql(f'UPDATE game_world_entity SET faction_template = {faction}, unit_flags = {flags | FOR_PVP} '
                 f'WHERE guid = {player.guid}')
