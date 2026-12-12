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
# The candidate set has no such sequence. Its Vampiric Embrace fixture explicitly
# casts the party heal, and Drain Soul ends after its first nonlethal tick.
WITNESSES = {}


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
