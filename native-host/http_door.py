"""Checks that the HTTP port refuses web pages of other sites and everyone but the Operator. Every other
check proves that the Operator gets an answer, and the Shard checks that Peer Shards reach each other."""

from http.client import HTTPConnection
import json
import stat

WEBSOCKET = {'Connection': 'Upgrade', 'Upgrade': 'websocket', 'Sec-WebSocket-Version': '13',
             'Sec-WebSocket-Key': 'dGhlIHNhbXBsZSBub25jZQ==', 'Sec-WebSocket-Protocol': 'v1.json.spacetimedb'}


def check_http_door(host):
    check_other_sites(host)
    check_strangers(host)


def check_other_sites(host):
    database, port = f'/v1/database/{host.database}', host.http_port
    requests = [
        (200, 'GET', '/v1/ping', {}, b''),
        (200, 'POST', '/v1/identity', {}, b''),
        (200, 'POST', f'{database}/sql', {}, b'SELECT id FROM game_account'),
        (200, 'OPTIONS', f'{database}/sql', {'Access-Control-Request-Method': 'POST'}, b''),
        (101, 'GET', f'{database}/subscribe?compression=None', WEBSOCKET, b''),
    ]
    local = [{}, {'Host': f'localhost:{port}'}, {'Origin': 'http://localhost:5173'}, {'Origin': f'http://127.0.0.1:{port}'}]
    other = [{'Origin': 'https://example.com'}, {'Origin': 'null'}, {'Host': f'example.com:{port}'},
             {'Host': f'example.com:{port}', 'Origin': f'http://example.com:{port}'}]
    for expected, method, path, headers, body in requests:
        for site in local:
            status, answer = send(host, method, path, host.token, body, headers | site)
            assert status == expected, (method, path, site, status, answer)
        for site in other:
            status, answer = send(host, method, path, host.token, body, headers | site)
            assert status == 403, (method, path, site, status, answer)


def check_strangers(host):
    mode = stat.S_IMODE(host.operator_token.stat().st_mode)
    assert mode == 0o600, f'the file with the token of the Operator has mode {mode:o}'
    used = f'/v1/database/{host.database}'
    new = f'{used}-stranger'
    issued = json.loads(host.request('/v1/identity', b'', 'POST'))['token']
    for token in (None, issued):
        for method, path, headers, body in [
            ('GET', f'{used}/subscribe?compression=None', WEBSOCKET, b''),
            ('POST', f'{used}/sql', {}, b'SELECT * FROM game_character'),
            ('POST', f'{used}/call/claim_operator', {}, b'[]'),
            ('GET', f'{used}/schema?version=10', {}, b''),
            ('GET', '/v1/metrics', {}, b''),
            ('POST', '/v1/identity', {}, b''),
            ('PUT', new, {}, b'\0asm'),
            ('POST', '/v1/database', {}, b'\0asm'),
            ('PUT', used, {}, b'\0asm'),
            ('PUT', f'{used}?clear=true', {}, b'\0asm'),
        ]:
            status, answer = send(host, method, path, token, body, headers)
            assert status == 403 and 'Only the Operator' in answer, (method, path, status, answer)
    # The `spacetime` CLI sends no token with these, and a browser none with its preflight request.
    for method, path in [('GET', '/v1/ping'), ('GET', f'{used}/identity'), ('GET', f'{used}/names'),
                         ('OPTIONS', f'{used}/sql')]:
        status, answer = send(host, method, path)
        assert status == 200, (method, path, status, answer)
    status, answer = send(host, 'POST', f'{used}/call-from-database/claim_operator', issued)
    assert status == 401, f'a stranger called as a Peer Shard: {status} {answer}'
    status, answer = send(host, 'GET', f'{new}/identity')
    assert status == 404, f'a refused publish kept its name: {status} {answer}'


def send(host, method, path, token=None, body=b'', headers={}):
    """Sends one request with exactly these headers. Returns the status and the text of the answer."""
    if token:
        headers = headers | {'Authorization': f'Bearer {token}'}
    connection = HTTPConnection('127.0.0.1', host.http_port, timeout=60)
    try:
        connection.request(method, path, body, headers)
        response = connection.getresponse()
        return response.status, response.read().decode()
    finally:
        connection.close()
