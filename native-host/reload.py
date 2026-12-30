import socket
import struct
import threading
import time

from headless import creates, packed_guid


def rename(host, old, new):
    """Equal-length names keep every offset. A library holds a name as text too."""
    assert len(old) == len(new)
    wasm = host.module.read_bytes()
    if host.native:
        assert old in wasm, f'{old} missing from the library'
        return wasm.replace(old, new)
    candidate = bytearray(wasm)
    offset = 8
    replacements = 0
    while offset < len(candidate):
        section = candidate[offset]
        offset += 1
        size = shift = 0
        while True:
            value = candidate[offset]
            offset += 1
            size |= (value & 0x7f) << shift
            if value < 0x80:
                break
            shift += 7
        if section == 11:
            # Equal-length names keep the WASM data section's offsets and lengths intact.
            body = candidate[offset:offset + size]
            replacements += body.count(old)
            candidate[offset:offset + size] = body.replace(old, new)
        offset += size
    assert replacements, f'{old} missing from WASM data section'
    return bytes(candidate)


def movement_times(packets, guid):
    # A relayed movement is the mover's packed GUID, then the movement flags and the client's timestamp.
    return [struct.unpack_from('<I', body, 1 + body[0].bit_count() + 4)[0]
            for opcode, body in packets if opcode == 0xb7 and packed_guid(body) == guid]


def commitlog_bytes(host):
    return sum(path.stat().st_size for path in host.data.glob('replicas/*/clog/*.log'))


def run(host):
    """Replaces the Module 20 times while two World Sessions move and speak. Then checks that a
    reducer the Host does not call can change under those sessions, and that a table the Host reads
    cannot. Leaves the Characters Reloadalpha and Reloadbeta."""
    before = commitlog_bytes(host)
    clients = []
    guids = []
    try:
        for name in ['Reloadalpha', 'Reloadbeta']:
            client = host.enter_world(name, at=(0, 0, 0, 0))
            client.socket.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
            client.socket.settimeout(120)
            clients.append(client)
            guids.append(client.guid)
        client, peer = clients
        guid = guids[0]
        assert guids[1] in creates(client.collect())
        def connected():
            rows = host.rows('SELECT connection_id, character_guid FROM game_native_player')
            return {guid: connection for connection, guid in rows}

        connections = connected()

        def assert_still_connected():
            current = connected()
            assert current == connections, (current, connections)

        items = host.rows(f'SELECT guid, entry, stack_count FROM game_item_instance WHERE owner_guid = {guid}')
        assert items
        host.call('debug_set_money', [guid, 123456])
        client.collect()
        peer.collect()
        sequence = 0
        traffic_seconds = 0
        previous_hash = host.rows('SELECT program_hash FROM st_module')
        last_line = 0
        for iteration in range(1, 21):
            candidate = host.variant(b'native-reload-check' + bytes([iteration]))
            stopped = threading.Event()
            sending = threading.Event()
            times = []
            failures = []

            def traffic():
                nonlocal sequence
                try:
                    while not stopped.is_set():
                        sequence += 1
                        client.send(0xb7, struct.pack('<IIffffI', 0, sequence * 10, iteration, 0, 0, 0, 0))
                        sending.set()
                        client.collect()
                        times.extend(movement_times(peer.collect(), guid))
                        stopped.wait(0.01)
                except Exception as error:
                    failures.append(error)

            worker = threading.Thread(target=traffic, daemon=True)
            started = time.monotonic()
            worker.start()
            try:
                host.wait_until(lambda: sending.is_set() or failures, 'no movement request was sent before replacement')
                assert not failures, (iteration, failures)
                start_sequence = sequence
                host.publish(candidate)
            finally:
                stopped.set()
                worker.join(timeout=10)
            traffic_seconds += time.monotonic() - started
            assert not worker.is_alive(), 'native requests stalled during replacement'
            assert not failures, (iteration, failures)

            def relayed():
                return any(time_ms > start_sequence * 10 for time_ms in times)

            # The Host flushes movement relays every 20 ms, which can be after the last fence.
            host.wait_until(lambda: relayed() or (times.extend(movement_times(peer.collect(), guid)) or relayed()),
                            'movement sent during replacement was not relayed')
            current_hash = host.rows('SELECT program_hash FROM st_module')
            assert current_hash != previous_hash, 'publish did not replace the Module'
            previous_hash = current_hash
            assert_still_connected()
            state = host.rows(f'SELECT x, money FROM game_world_entity WHERE guid = {guid}')
            assert state == [[iteration, 123456]], (iteration, state)
            assert sorted(host.rows(f'SELECT guid, entry, stack_count FROM game_item_instance WHERE owner_guid = {guid}')) == sorted(items)
            text = f'Reload {iteration}'.encode()
            # Chat flood control mutes eleven lines under a second apart, so pace them past it.
            time.sleep(max(0, last_line + 1.1 - time.monotonic()))
            last_line = time.monotonic()
            client.send(0x95, struct.pack('<II', 0, 7) + text + b'\0')
            received = client.collect()
            assert any(opcode == 0x96 and text in body for opcode, body in received), (
                iteration, [opcode for opcode, _ in received])
            assert any(opcode == 0x96 and text in body for opcode, body in peer.collect())
        try:
            host.publish(b'not a Module')
        except RuntimeError:
            pass
        else:
            raise AssertionError('a malformed Module was published')
        for client in clients:
            client.collect()
        speaker, listener = clients
        # A turn that waits in the Host gets to the new rules.
        speaker.send(0xb7, struct.pack('<IIffffI', 0, sequence * 10 + 10, iteration, 0, 0, 0, 0))
        speaker.collect()
        speaker.send(0xda, struct.pack('<IIffffI', 0, sequence * 10 + 20, iteration, 0, 0, 2, 0))
        while (packet := listener.read())[0] != 0xda or packed_guid(packet[1]) != guid:
            pass
        # A renamed reducer is one reducer removed and one added.
        host.publish(rename(host, b'debug_set_money', b'debug_set_monei'))
        previous_hash, replaced = host.rows('SELECT program_hash FROM st_module'), previous_hash
        assert previous_hash != replaced, 'publish did not replace the Module'
        host.call('debug_set_monei', [guid, 654321])
        assert host.rows(f'SELECT money, orientation FROM game_world_entity WHERE guid = {guid}') == [[654321, 2]]
        assert_still_connected()
        time.sleep(max(0, last_line + 1.1 - time.monotonic()))
        speaker.send(0x95, struct.pack('<II', 0, 7) + b'Reload schema\0')
        assert any(opcode == 0x96 and b'Reload schema' in body for opcode, body in speaker.collect())
        assert any(opcode == 0x96 and b'Reload schema' in body for opcode, body in listener.collect())
        try:
            host.publish(rename(host, b'game_native_player', b'game_native_plaier'))
        except RuntimeError as error:
            assert 'Development reload cannot change a `game_native_` table' in str(error), error
        else:
            raise AssertionError('development Host accepted a rename of a table it reads')
        assert host.rows('SELECT program_hash FROM st_module') == previous_hash
        for client in clients:
            client.collect()
        assert_still_connected()
        print(f'{sequence} movement requests ({sequence / traffic_seconds:.1f}/s) during 20 development reloads')
        print(f'Reload storage: Module {host.module.stat().st_size} bytes; commit log grew {commitlog_bytes(host) - before} bytes')
    finally:
        for client in clients:
            client.close()
