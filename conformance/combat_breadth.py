"""Combat outcome breadth from complete build-5875 Golden Trace packets."""


KEY = 'combat_outcomes'
TITLE = 'Combat outcomes'
UNIT = 'outcome'
METHOD = (
    'Each white swing or direct spell hit outcome has weight one. White swings use the victim '
    'state and '
    'hit flags in SMSG_ATTACKERSTATEUPDATE with spell id zero. Direct spell damage uses the '
    'critical flag in SMSG_SPELLNONMELEEDAMAGELOG, and refused spell targets use the miss reason '
    'in SMSG_SPELL_GO. Statistical traces contribute no evidence.'
)

SMSG_ATTACKERSTATEUPDATE = 0x14A
SMSG_SPELLNONMELEEDAMAGELOG = 0x250
SMSG_SPELL_GO = 0x132

# vmangos DamageStructs.h, Unit::CalculateMeleeDamage and SpellDefines.h at d9173eca.
SWING_STATES = {2: 'Dodge', 3: 'Parry', 5: 'Block', 6: 'Evade', 7: 'Immune'}
SWING_FLAGS = {
    0x10: 'Miss', 0x800: 'Block', 0x80: 'Critical',
    0x4000: 'Glancing', 0x8000: 'Crushing',
}
SPELL_MISSES = {
    1: 'Miss', 2: 'Resist', 3: 'Dodge', 4: 'Parry', 5: 'Block',
    6: 'Evade', 7: 'Immune', 8: 'Immune (all effects rejected)', 11: 'Reflect',
}
# The reference's deflect roll is commented out. Absorb is reported as mitigation,
# and the reference does not emit SPELL_MISS_ABSORB.
NAMES = {
    **{f'swing_{name.lower()}': f'White swing: {name}'
       for name in ('Normal', *SWING_STATES.values(), *SWING_FLAGS.values())},
    **{f'spell_miss_{code}': f'Spell: {name}' for code, name in SPELL_MISSES.items()},
    'spell_normal': 'Direct spell damage: Normal',
    'spell_critical': 'Direct spell damage: Critical',
}
HANDLED = set(NAMES) - {'spell_miss_11'}


def complete_goldens(traces):
    for trace in traces:
        if (trace['header']['origin']['kind'] == 'golden'
                and not any(key.endswith('roll_check') for key in trace)):
            yield trace


def swing_outcome(fields):
    if fields.get('spell') != 0 or not fields.get('attacker') or not fields.get('victim'):
        return None
    state = fields.get('victim_state')
    if state in SWING_STATES:
        return SWING_STATES[state]
    flags = fields.get('hit_info', 0)
    for bit, outcome in SWING_FLAGS.items():
        if flags & bit:
            return outcome
    if state == 1 and flags & 0x2 and fields.get('damage', 0) > 0:
        return 'Normal'
    return None


def packet_outcomes(packet):
    fields = {key: field['value'] for key, field in packet['fields'].items()}
    opcode = packet['opcode']
    if opcode == SMSG_ATTACKERSTATEUPDATE:
        outcome = swing_outcome(fields)
        if outcome:
            yield f'swing_{outcome.lower()}'
    elif opcode == SMSG_SPELLNONMELEEDAMAGELOG:
        if (fields.get('spell') and fields.get('caster') and fields.get('target')
                and fields.get('periodic') == 0 and fields.get('damage', 0) > 0):
            yield 'spell_critical' if fields['hit_info'] & 0x2 else 'spell_normal'
    elif opcode == SMSG_SPELL_GO and fields.get('spell') and fields.get('caster'):
        for miss in fields.get('misses', ()):
            details = miss['value']
            code = details.get('reason', {}).get('value')
            if code in SPELL_MISSES and details.get('guid', {}).get('value'):
                yield f'spell_miss_{code}'


def measure(_connection, traces):
    users = {kind: {kind} for kind in NAMES}
    evidence = {}
    for trace in complete_goldens(traces):
        scenario = trace['header']['scenario']
        for packet in trace['packets']:
            for kind in packet_outcomes(packet):
                evidence[kind] = min(evidence.get(kind, (scenario, kind)), (scenario, kind))
    return users, evidence, HANDLED, NAMES
