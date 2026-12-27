from concurrent.futures import ThreadPoolExecutor
import socket
import struct
import unittest
import zlib

from headless import World, read_exact, update_blocks
from walk_wire import updates


class Plain:
    @staticmethod
    def encrypt(data):
        return data

    decrypt = encrypt


def pong_frame(sequence):
    return struct.pack('>H', 6) + struct.pack('<HI', 0x1dd, sequence)


class CollectTest(unittest.TestCase):
    def world(self, timeout):
        client, self.server = socket.socketpair()
        self.addCleanup(client.close)
        self.addCleanup(self.server.close)
        client.settimeout(timeout)
        self.server.settimeout(timeout)
        world = World.__new__(World)
        world.socket, world.encrypt, world.decrypt = client, Plain, Plain
        return world

    def ping_sequence(self):
        return struct.unpack('<xxxxxxII', read_exact(self.server, 14))[0]

    def test_logout_completion_survives_a_lost_fence(self):
        world = self.world(timeout=5)
        logout = [(0x4c, bytes([0, 0, 0, 0, 1])), (0x4d, b'')]

        def lose_first_pong():
            self.ping_sequence()
            for opcode, body in logout:
                self.server.sendall(struct.pack('>H', len(body) + 2) + struct.pack('<H', opcode) + body)
            self.server.sendall(pong_frame(self.ping_sequence()))

        with ThreadPoolExecutor(max_workers=1) as peer:
            reply = peer.submit(lose_first_pong)
            self.assertEqual(world.collect(), logout)
            reply.result()

    def test_a_compressed_update_has_the_blocks_of_the_plain_ones(self):
        unit = bytes([3, 0x70]) + bytes(52) + struct.pack('<I', 1)
        fields = bytes([1]) + struct.pack('<II', 1 << 3, 51000)
        blocks = [bytes([2, 1, 7]) + unit + fields, bytes([0, 1, 8]) + fields, bytes([3, 1, 9]) + unit + fields]
        joined = struct.pack('<IB', len(blocks), 0) + b''.join(blocks)
        body = struct.pack('<I', len(joined)) + zlib.compress(joined)
        world = self.world(timeout=5)
        self.server.sendall(struct.pack('>HH', len(body) + 2, 0xf601) + body)
        opcode, received = world.read()
        plain = [(0xa9, struct.pack('<IB', 1, 0) + block) for block in blocks]
        self.assertEqual([block for _, block in update_blocks([(opcode, received)])],
                         [block for _, block in update_blocks(plain)])
        self.assertEqual(list(updates(received)), [update for _, body in plain for update in updates(body)])

    def test_a_session_that_never_answers_times_out(self):
        with self.assertRaises(TimeoutError):
            self.world(timeout=2).collect()


if __name__ == '__main__':
    unittest.main()
