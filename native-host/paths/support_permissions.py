"""Walk tickets and World Session administration on two dedicated Accounts.

Set WALK_SUPPORT_REALM_DIR to the local Realm directory containing its ./realm wrapper.
"""

from contextlib import closing
import os
from pathlib import Path
from struct import pack
import subprocess
import time

from headless import Logon
from walk_client import Client, check
from walk_wire import opcode, u32

CREATE, CREATED = 0x205, 0x206
EDIT, EDITED = 0x207, 0x208
GET, TICKET = 0x211, 0x212
DELETE, DELETED = 0x217, 0x218
STATUS, ENABLED = 0x21a, 0x21b
QUEST_CATEGORY = 7
REFUSAL = b'This command is not available to you.'
SUBMISSION = b'Walk ticket about a quest.'
REVISION = b'Walk ticket with updated quest details.'
ANSWER = b'The quest can be picked up again.'


def realm_command(*args):
    directory = os.getenv('WALK_SUPPORT_REALM_DIR')
    check(directory, 'set WALK_SUPPORT_REALM_DIR to the local Realm directory')
    reply = subprocess.run(['./realm', *args], cwd=Path(directory).expanduser(),
                           capture_output=True, text=True, timeout=8)
    check(reply.returncode == 0, f'Realm wrapper {args[0]} exited {reply.returncode}')
    return reply.stdout


def expect_word(client, request, payload, response, code):
    body = client.request(request, payload, response)
    check(body == pack('<I', code), f'opcode {response:#x} body={body.hex()}')


def ticket(client):
    body = client.request(GET, b'', TICKET)
    check(body[:4] == pack('<I', 6), f'ticket status bytes={body[:4].hex()}')
    text, terminator, metadata = body[4:].partition(b'\0')
    check(terminator and len(metadata) == 15 and metadata[-1] in (0, 1),
          'SMSG_GMTICKET_GETTICKET has invalid text or metadata')
    return text, metadata[0], bool(metadata[-1])


def system_chat(client, command):
    for body in client.chat(command):
        if body[:1] == b'\x0a':
            # System chat carries a language, a sender GUID and a sized C string before the tag.
            check(len(body) >= 19 and u32(body, 13) == len(body) - 18 and body[-2] == 0,
                  'invalid SMSG_MESSAGECHAT system text')
            yield body[17:-2]


def refuse_review(client, owner):
    before = ticket(owner)
    replies = list(system_chat(client, f'.ticket viewname {owner.name}'))
    check(REFUSAL in replies, 'missing staff command refusal')
    if client is not owner:
        owner.collect()
    check(ticket(owner) == before, 'ticket or viewed flag changed')
    return 'Staff review refused, ticket text, category and viewed flag unchanged'


def run(walk):
    step = walk.step
    player = walk.player
    check(len(walk.clients) >= 2, 'two dedicated Accounts required')
    staff = walk.clients[1]
    replacement = Client(player.args, player.account, player.password)
    walk.clients.append(replacement)
    account_id = None

    def create_at_selection(client):
        client.logon()
        return client.create(race=3, job=1)

    def selection_ignores_world_requests():
        player.send(0x95, pack('<II', 0, 7) + b'Walk selection check.\0')
        x, y, z = player.identity[-1]
        stamp = int(time.monotonic() * 1000) & 0xffffffff
        player.send(0xee, pack('<IIffffI', 0, stamp, x + 1, y, z, 0, 0))
        replies = [opcode(code) for code, _ in player.collect()]
        check(not replies, f'World request replies at Character selection: {replies}')
        check(player.roster().get(player.name) == player.identity,
              'Character roster details changed before World entry')
        return 'Chat and movement gave no replies, ping worked and Character details matched'

    def enter_staff():
        create_at_selection(staff)
        return staff.enter()

    def status():
        expect_word(player, STATUS, b'', ENABLED, 1)
        return 'SMSG_GMTICKET_SYSTEMSTATUS enabled=1'

    def submit():
        payload = pack('<BIfff', QUEST_CATEGORY, player.map, *player.point) + SUBMISSION + b'\0\0'
        expect_word(player, CREATE, payload, CREATED, 2)
        return 'SMSG_GMTICKET_CREATE result=2'

    def edit():
        expect_word(player, EDIT, bytes([QUEST_CATEGORY]) + REVISION + b'\0', EDITED, 4)
        return 'SMSG_GMTICKET_UPDATETEXT result=4'

    def read():
        check(ticket(player) == (REVISION, QUEST_CATEGORY, False),
              'edited text, category or viewed flag differs')
        return 'SMSG_GMTICKET_GETTICKET status=6 with revised text and quest category'

    def delete():
        expect_word(player, DELETE, b'', DELETED, 9)
        check(player.wait(TICKET) == pack('<I', 10), 'delete did not clear the ticket window')
        expect_word(player, GET, b'', TICKET, 10)
        return 'Delete result=9, immediate and fresh ticket status=10'

    def operator():
        nonlocal account_id
        args = player.args
        check(args.host == '127.0.0.1', 'Operator steps require a loopback Realm')
        listeners = realm_command('status').splitlines()
        check(f'logon 127.0.0.1:{args.logon_port}: listening' in listeners
              and f'world 127.0.0.1:{args.port}: listening' in listeners,
              'Realm wrapper listeners differ from the walk endpoint')
        rows = realm_command('sql', f'SELECT account_id FROM game_character WHERE guid = {player.guid}')
        ids = [int(line.strip()) for line in rows.splitlines() if line.strip().isdigit()]
        check(len(ids) == 1, 'Realm wrapper could not identify the new Character’s Account')
        account_id = ids[0]
        return 'Wrapper matches client endpoints and found the new Character’s Account'

    def staff_role(enabled):
        realm_command('character', 'gm', staff.name, str(enabled).lower())
        return 'GM commands granted' if enabled else 'GM commands revoked'

    def view():
        text, category, viewed = ticket(player)
        replies = system_chat(staff, f'.ticket viewname {player.name}')
        check(any(line.endswith(text) for line in replies), 'GM did not receive the ticket text')
        player.collect()
        check(not viewed and ticket(player) == (text, category, True),
              'owner ticket window did not switch to viewed')
        return 'GM received the submitted text and the owner saw its viewed flag'

    def complete():
        text, category, _ = ticket(player)
        staff.chat(f'.ticket complete {player.name} {ANSWER.decode()}')
        player.collect()
        updated, new_category, _ = ticket(player)
        check(updated.startswith(text + b'\n') and updated.endswith(ANSWER) and new_category == category,
              'owner ticket window did not show the GM answer with the original text')
        return 'Owner ticket window shows the original text and the GM answer'

    def reenter():
        replacement.logon()
        replacement.name, replacement.guid = player.name, player.guid
        identity = replacement.roster().get(player.name)
        check(identity and identity[0] == player.guid, 'original Character GUID missing from roster')
        replacement.enter()
        return 'Original Character returned to the World'

    def duplicate():
        reenter()
        player.world.read_until_closed()
        replacement.collect()
        return 'First World Session reached EOF, second World Session answered a ping'

    def kick():
        replacement.collect()
        realm_command('sql', f'DELETE FROM game_session WHERE account_id = {account_id}')
        try:
            replacement.world.fence()
        except (BrokenPipeError, ConnectionResetError):
            pass
        replacement.world.read_until_closed()
        return 'Operator ended the Session and the client reached EOF'

    def ban():
        replacement.close()
        try:
            realm_command('sql', f'UPDATE game_account SET banned = true WHERE id = {account_id}')
            with closing(Logon(player.args.logon_port, host=player.args.host)) as login:
                status = login.challenge(player.account)
            check(status == 3, f'CMD_AUTH_LOGON_CHALLENGE status={status}')
        finally:
            realm_command('sql', f'UPDATE game_account SET banned = false WHERE id = {account_id}')
        return 'Logon challenge returned FailBanned (3), then the Operator lifted the ban'

    step('player_create', 'Normal Account creates a Dwarf Warrior', lambda: create_at_selection(player))
    step('selection_world_requests', 'Character selection ignores chat and movement',
         selection_ignores_world_requests, needs=['player_create'])
    step('player_enter', 'Normal Character enters the World', player.enter, needs=['player_create'])
    step('ticket_status', 'Ticket window reports support enabled', status, needs=['player_enter'])
    step('ticket_submit', 'Create one ticket', submit, needs=['player_enter'])
    step('ticket_edit', 'Save the revised text', edit, needs=['ticket_submit'])
    step('ticket_read', 'Read the revised ticket', read, needs=['ticket_edit'])
    step('player_review_refused', 'Normal Account cannot mark a ticket viewed',
         lambda: refuse_review(player, player), needs=['ticket_submit'])
    step('operator', 'Wrapper targets the same local Realm and fixture Account',
         operator, needs=['player_enter'], assisted=True)
    step('staff_enter', 'Second Character enters the World', enter_staff)
    try:
        step('staff_grant', 'Operator grants GM commands', lambda: staff_role(True),
             needs=['operator', 'staff_enter'], assisted=True)
        step('staff_view', 'GM views the owner’s ticket', view,
             needs=['staff_grant', 'ticket_submit'])
        step('staff_complete', 'GM answer reaches the owner', complete,
             needs=['staff_grant', 'ticket_submit'])
    finally:
        step('staff_revoke', 'Operator revokes GM commands', lambda: staff_role(False),
             needs=['operator', 'staff_enter'], assisted=True)
    step('revoked_review_refused', 'Same World Session loses access to staff review',
         lambda: refuse_review(staff, player), needs=['staff_view', 'staff_revoke'])
    step('ticket_delete', 'Owner removes the ticket and reads an empty window', delete,
         needs=['ticket_submit'])
    step('session_replace', 'Second login ends the first World Session', duplicate, needs=['player_enter'])
    step('session_kick', 'Operator ends the World Session', kick,
         needs=['operator', 'session_replace'], assisted=True)
    step('kick_reconnect', 'Same Character can re-enter after kick', reenter, needs=['session_kick'])
    step('account_ban', 'Fresh logon returns FailBanned (3) and ban is lifted', ban,
         needs=['operator'], assisted=True)
    step('ban_reconnect', 'Same Character can re-enter after unban', reenter, needs=['operator'])
