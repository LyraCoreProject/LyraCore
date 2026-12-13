"""Quest completion requirements in the patch-10 World Source and build-5875 Golden Traces."""

from collections import defaultdict


KEY = 'quest_objectives'
TITLE = 'Quest objectives'
UNIT = 'quest'
METHOD = (
    'Each active quest (latest patch through 10, even Method) counts once per requirement kind, '
    'or once for no listed objective. SMSG_QUESTUPDATE_COMPLETE shows area or event credit. '
    'SMSG_QUESTGIVER_QUEST_COMPLETE shows other requirements met at turn-in '
    '(only items and costs for Method 0). Handled means a Module credit or completion path exists.'
)

# The first four ids match lyracore_shared::quest::objective_kind. The rest distinguish
# requirements expressed by separate columns, including casts on counted targets.
CREATURE = 0
ITEM = 1
GAMEOBJECT = 2
AREA_TRIGGER = 3
EVENT = 4
CAST_CREATURE = 5
CAST_GAMEOBJECT = 6
REPUTATION = 7
MONEY = 8
TIMED = 9
NO_OBJECTIVE = 10
NAMES = {
    CREATURE: 'Creature credit',
    ITEM: 'Collect item',
    GAMEOBJECT: 'Use GameObject',
    AREA_TRIGGER: 'Explore area trigger',
    EVENT: 'Event without area trigger',
    CAST_CREATURE: 'Cast on creature',
    CAST_GAMEOBJECT: 'Cast on GameObject',
    REPUTATION: 'Reputation objective',
    MONEY: 'Pay money',
    TIMED: 'Time limit',
    NO_OBJECTIVE: 'No listed objective',
}

# module/src/quest.rs: credit_objective, apply_eventai_credit (creature casts),
# quest_is_complete (including reputation and empty objectives), quest_timer_pass and rewardable_auto_complete.
HANDLED = {CREATURE, ITEM, GAMEOBJECT, AREA_TRIGGER, EVENT, CAST_CREATURE, REPUTATION, MONEY, TIMED,
           NO_OBJECTIVE}
SMSG_QUESTGIVER_QUEST_COMPLETE = 0x191
SMSG_QUESTUPDATE_COMPLETE = 0x198


def objectives(connection):
    slots = ', '.join(f'ReqItemId{i}, ReqItemCount{i}, ReqCreatureOrGOId{i}, '
                      f'ReqCreatureOrGOCount{i}, ReqSpellCast{i}' for i in range(1, 5))
    rows = connection.execute(f'''
        SELECT entry, Method, SpecialFlags, RepObjectiveFaction, RewOrReqMoney, LimitTime, {slots}
        FROM quest_template
        JOIN (SELECT entry, MAX(patch) AS patch FROM quest_template
              WHERE patch <= 10 GROUP BY entry) USING (entry, patch)
        WHERE entry > 0 AND (Method & 1) = 0
    ''')
    triggers = {quest for (quest,) in connection.execute(
        'SELECT quest FROM areatrigger_involvedrelation WHERE id > 0')}
    for entry, method, flags, faction, money, timer, *values in rows:
        kinds = set()
        for i in range(0, len(values), 5):
            item, quantity, target, count, spell = values[i:i + 5]
            if item > 0 and quantity > 0:
                kinds.add(ITEM)
            if target > 0 and count > 0:
                kinds.add(CAST_CREATURE if spell else CREATURE)
            if target < 0 and count > 0:
                kinds.add(CAST_GAMEOBJECT if spell else GAMEOBJECT)
        # As in world_import_quests::event_requirements, an area trigger supplies the event.
        if entry in triggers:
            kinds.add(AREA_TRIGGER)
        elif flags & 2:
            kinds.add(EVENT)
        if faction:
            kinds.add(REPUTATION)
        if money < 0:
            kinds.add(MONEY)
        if timer > 0:
            kinds.add(TIMED)
        yield entry, method, kinds or {NO_OBJECTIVE}


def measure(connection, traces):
    events, rewards = {}, {}
    packets = {SMSG_QUESTUPDATE_COMPLETE: events, SMSG_QUESTGIVER_QUEST_COMPLETE: rewards}
    for trace in traces:
        if trace['header']['origin']['kind'] != 'golden':
            continue
        scenario = trace['header']['scenario']
        for packet in trace['packets']:
            evidence = packets.get(packet['opcode'])
            if evidence is not None and 'entry' in packet['fields']:
                entry = packet['fields']['entry']['value']
                evidence[entry] = min(scenario, evidence.get(entry, scenario))

    users = defaultdict(set)
    covered = {}
    for entry, method, kinds in objectives(connection):
        for kind in kinds:
            users[kind].add(entry)
            # Player::AreaExploredOrEventHappens sends the event before CanCompleteQuest.
            # CanRewardQuest checks only items and costs of auto-complete quests.
            if kind in (AREA_TRIGGER, EVENT):
                scenario = events.get(entry)
            elif method != 0 or kind in (ITEM, MONEY):
                scenario = rewards.get(entry)
            else:
                continue
            if scenario is not None:
                proof = (scenario, entry)
                covered[kind] = min(proof, covered.get(kind, proof))
    return dict(users), covered, HANDLED, NAMES
