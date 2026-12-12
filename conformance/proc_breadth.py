"""Weighted spell proc trigger breadth for the build-5875 trainable class spells."""

from collections import defaultdict

from combat_breadth import complete_goldens
from spell_counts import BUILD, counts, latest


KEY = 'proc_triggers'
TITLE = 'Spell proc triggers'
UNIT = 'spell'
METHOD = (
    'Each effective proc flag bit is weighted by the trainable spells carrying it, '
    'including build-matched spell_proc_event overrides inherited from the first rank. '
    'Evidence requires a reviewed packet sequence that shows the proc firing from a specific '
    'event. Aura application and explicit casts of the triggered spell do not qualify. '
    'Handling counts Module event dispatch and spell-specific paths that implement the trigger.'
)

# vmangos SpellDefines.h, ProcFlags at d9173eca. Kinds are the masks, not bit positions.
NAMES = {1 << bit: name for bit, name in enumerate((
    'HEARTBEAT', 'KILL', 'DEAL_MELEE_SWING', 'TAKE_MELEE_SWING',
    'DEAL_MELEE_ABILITY', 'TAKE_MELEE_ABILITY', 'DEAL_RANGED_ATTACK', 'TAKE_RANGED_ATTACK',
    'DEAL_RANGED_ABILITY', 'TAKE_RANGED_ABILITY', 'DEAL_HELPFUL_ABILITY', 'TAKE_HELPFUL_ABILITY',
    'DEAL_HARMFUL_ABILITY', 'TAKE_HARMFUL_ABILITY', 'DEAL_HELPFUL_SPELL', 'TAKE_HELPFUL_SPELL',
    'DEAL_HARMFUL_SPELL', 'TAKE_HARMFUL_SPELL', 'DEAL_HARMFUL_PERIODIC', 'TAKE_HARMFUL_PERIODIC',
    'TAKEN_ANY_DAMAGE', 'ON_TRAP_ACTIVATION', 'MAIN_HAND_WEAPON_SWING', 'OFF_HAND_WEAPON_SWING',
))}

HANDLED = {
    0x2,  # combat::death grants the Drain Soul shard on an eligible kill.
    # spell::proc::hit_bits, damage flags, and trap activation.
    0x4, 0x8, 0x10, 0x20, 0x40, 0x80,
    0x10000, 0x20000, 0x40000, 0x80000, 0x100000, 0x200000, 0x800000,
}

# Reviewed (scenario, checkpoint, source spell, proc flag) keys map to an ordered tuple
# of (opcode, required decoded fields). Include the trigger event and the observable
# proc result, with enough actor and spell identity to rule out an unrelated cast.
WITNESSES = {}

# These reviewed duels bind attacker 4 and defender 5. The aura slot determines
# which byte of UNIT_FIELD_AURAAPPLICATIONS contains Inner Fire's charge count.
DUELS = {
    'inner_fire_swing': 'b41454d21c63236e05e90fe46a48a0dbad4e084d52e296f082447c12bcab5a14',
    'inner_fire_strikes': 'e7d39fc5fcfbc6e9b8d562f9ec5d59f0ab0686166d93fb704a5fa49bf8f5fe7e',
    'inner_fire_ranged': 'f0ca8e019fec24828f8d0ca467e0f475c48468d0bc26ae64aeffed3a2de67d18',
    'cheetah_impact': 'a4a213d9f218ed00771139c4a19af347b920a5a16bb8d058787eeef853a68d4d',
}


CHALLENGED_DUELS = {
    'wisdom_strike': 'd3cb505c969540d838302b0edeca58985ae9d9a485e7454a8df1351947013b8f',
    'seal_swing': 'b12a3bce50ee3bf71d4b7a28663a40caeb3bdbefca0f2f665506c1ffc325f270',
    'duel_periodic_break': '5f8a95bb9fcd232dbf032f8deb9429c47e5122b0ec5329d3d6ee129d47b22b75',
    'cheetah_magic': '6867a53c901fbae1e15317d89434e7f4e4f9a0af93f4ccd207fd77f0a84221b9',
}


def duel_evidence(trace):
    name = trace['header']['scenario']
    header = trace['header']
    if name in CHALLENGED_DUELS:
        if (header.get('scenario_sha256') != CHALLENGED_DUELS[name]
                or header.get('characters') != {'challenger': 4, 'challenged': 5}):
            return
        # Follow one observer to avoid mixing duplicate broadcasts across recipients.
        packets = iter(p for p in trace['packets'] if p.get('character') == 'challenged')
    elif name in DUELS and header.get('scenario_sha256') == DUELS[name]:
        packets = iter(trace['packets'])
    else:
        return

    def observed(step, opcode, *, subject=5, **expected):
        for packet in packets:
            if packet['checkpoint'] != step or packet['opcode'] != opcode:
                continue
            fields = packet['fields']
            if opcode == 169:
                rows = (obj['value'] for obj in fields.get('objects', {}).get('value', []))
                candidates = (row.get('values', {}).get('value', {}) for row in rows
                              if row.get('guid', {}).get('value') == subject)
            else:
                candidates = [fields]
            if any(all(row.get(key, {}).get('value') == value for key, value in expected.items())
                   for row in candidates):
                return True
        return False

    if name == 'cheetah_magic':
        # 26364 is class MAGIC with neither AUTO_REPEAT nor TREAT_AS_PERIODIC in build 5875.
        hit = dict(caster=4, target=5, spell=26364, school=3, periodic=0, damage=13)
        if any(p['checkpoint'] == 'unprotected' and p['opcode'] == 306
               and p['fields'].get('spell', {}).get('value') == 15571 for p in trace['packets']):
            return
        if (observed('unprotected', 592, **hit)
                and observed('cheetah', 169, field_47=5118)
                and observed('impact', 592, **hit)
                and observed('impact', 306, caster=5, spell=15571)
                and observed('impact', 169, field_79=15571)):
            yield 0x20000, (name, 5118)

    if name == 'duel_periodic_break':
        # HandleRemoveByDamageChanceProc uses 25 * victim level - 150, or 100 at level 10.
        # Corruption ticks after Roots is present. Unroot and slot removal follow the tick.
        if (observed('corruption', 169, field_79=25311)
                and observed('roots', 306, caster=4, spell=339)
                and observed('roots', 794, guid=5)
                and observed('roots', 169, field_80=339)
                and observed('roots', 590, caster=4, target=5, spell=25311, aura=3, damage=137)
                and observed('roots', 772, guid=5)
                and observed('roots', 169, field_80=0, field_22=94)):
            yield 0x80000, (name, 339)

    if name == 'seal_swing':
        # Rank 1 Seal of Righteousness triggers Holy damage 25742 after the white swing.
        if (observed('seal', 169, subject=4, field_47=21084)
                and observed('swing', 323, attacker=4, victim=5)
                and observed('swing', 330, attacker=4, victim=5, spell=0, damage=2)
                and observed('swing', 592, caster=4, target=5, spell=25742, school=1, damage=1)
                and observed('swing', 169, field_22=49)):
            yield 0x4, (name, 21084)

    if name == 'wisdom_strike':
        # At 20 PPM a 3625 ms attack interval puts the proc chance above 100%.
        if (observed('seal', 169, subject=4, field_47=20166, field_23=2147)
                and observed('barkskin', 169, subject=4, field_48=22839, field_126=3625)
                and observed('strike', 592, caster=4, target=5, spell=2816, damage=196)
                and observed('strike', 306, caster=4, spell=20168)
                and observed('strike', 337, caster=4, target=4, spell=20168, power=0, amount=50)
                and observed('strike', 169, subject=4, field_23=2197)):
            yield 0x10, (name, 20166)

    if name in CHALLENGED_DUELS:
        return

    if name == 'cheetah_impact':
        # Spell 6560 has damage class zero in build 5875. Compare the same hit
        # before and after Aspect of the Cheetah, then require the triggered Daze.
        hit = dict(caster=4, target=5, spell=6560, damage=100)
        if (observed('unprotected', 592, **hit)
                and observed('cheetah', 169, field_47=5118)
                and observed('impact', 592, **hit)
                and observed('impact', 306, caster=5, spell=15571)
                and observed('impact', 169, field_79=15571)):
            yield 0x2000, (name, 5118)
        return

    slot, attacks = {
        'inner_fire_swing': (1, [('swing', 0, 2, 0x8)]),
        'inner_fire_ranged': (2, [('shot', 75, 1, 0x80)]),
        'inner_fire_strikes': (0, [('melee', 2816, 186, 0x20), ('ranged', 23675, 93, 0x200)]),
    }[name]
    shift = 8 * slot
    if not observed('inner_fire', 169, field_113=19 << shift, **{f'field_{47 + slot}': 588}):
        return
    for index, (step, spell, damage, kind) in enumerate(attacks):
        if spell:
            hit = observed(step, 592, caster=4, target=5, spell=spell, damage=damage)
        else:
            hit = observed(step, 330, attacker=4, victim=5, spell=0, damage=damage)
        if not hit or not observed(step, 169, field_113=(18 - index) << shift):
            return
        yield kind, (name, 588)


def universe(connection):
    spells = latest(connection, 'spell_template', 'entry', ['entry', 'procFlags'])
    overrides = dict(connection.execute('''
        SELECT entry, procFlags FROM spell_proc_event WHERE ? BETWEEN build_min AND build_max
    ''', (BUILD,)))
    first_ranks = dict(connection.execute('''
        SELECT spell_id, first_spell FROM spell_chain WHERE ? BETWEEN build_min AND build_max
    ''', (BUILD,)))
    trainable = {spell['id'] for row in counts(connection) for spell in row['spells']}
    users = defaultdict(set)
    for spell, baseline in spells:
        if spell not in trainable:
            continue
        first = first_ranks.get(spell, spell)
        flags = overrides.get(spell, overrides.get(first, 0)) or baseline
        while flags:
            kind = flags & -flags
            users[kind].add(spell)
            flags ^= kind
    return dict(users)


def witnesses_in_trace(trace, witnesses):
    scenario = trace['header']['scenario']
    yield from duel_evidence(trace)
    for (name, checkpoint, spell, kind), sequence in witnesses.items():
        if scenario != name:
            continue
        packets = iter(packet for packet in trace['packets'] if packet['checkpoint'] == checkpoint)
        if sequence and all(
            any(packet['opcode'] == opcode
                and all(packet['fields'].get(key, {}).get('value') == value
                        for key, value in fields.items())
                for packet in packets)
            for opcode, fields in sequence
        ):
            yield kind, (scenario, spell)


def measure(connection, traces):
    users = universe(connection)
    evidence = {}
    for trace in complete_goldens(traces):
        for kind, witness in witnesses_in_trace(trace, WITNESSES):
            if witness[1] in users.get(kind, ()):
                evidence[kind] = min(evidence.get(kind, witness), witness)
    labels = {kind: NAMES.get(kind, f'Unknown flag {kind:#x}') for kind in users}
    return users, evidence, HANDLED, labels
