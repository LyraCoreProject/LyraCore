"""Checks that the HTTP port refuses web pages of other sites, and that only the Operator creates a
database. Every Host that a check starts proves that the Operator can."""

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
    module = host.module.read_bytes()
    used = f'/v1/database/{host.database}'
    new = f'{used}-stranger'
    issued = json.loads(host.request('/v1/identity', b'', 'POST', authenticated=False))['token']
    for token in (None, issued):
        for method, path, reason in [
            ('PUT', new, 'Only the Operator'),
            ('POST', '/v1/database', 'Only the Operator'),
            ('PUT', used, 'not authorized'),
            ('PUT', f'{used}?clear=true', 'not authorized'),
        ]:
            status, answer = send(host, method, path, token, module)
            assert status == 403 and reason in answer, (method, path, status, answer)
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
