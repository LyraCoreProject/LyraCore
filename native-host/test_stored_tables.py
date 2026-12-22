from pathlib import Path
from struct import pack
from tempfile import TemporaryDirectory
import unittest

from stored_tables import crc32c, logged_transactions


def commit(offset):
    """A commit of one transaction that changed nothing."""
    body = pack('<QQHI', offset, 0, 1, 1) + bytes(1)
    return body + pack('<I', crc32c(body))


class StoredTablesTest(unittest.TestCase):
    def read(self, *commits):
        with TemporaryDirectory() as directory:
            segment = Path(directory, '0.stdb.log')
            segment.write_bytes(b'(ds)^2\x01\x00\x00\x00' + b''.join(commits) + bytes(64))
            return len(list(logged_transactions([segment], {})))

    def test_the_checksum_is_crc32c(self):
        self.assertEqual(crc32c(b'123456789'), 0xe3069283)

    def test_a_last_commit_that_is_cut_off_does_not_count(self):
        whole, cut = commit(0), commit(1)
        self.assertEqual(self.read(whole, cut), 2)
        self.assertEqual(self.read(whole, cut[:-1] + bytes(1)), 1)

    def test_damage_before_the_last_commit_fails(self):
        damaged = bytearray(commit(0))
        damaged[22] ^= 0x80
        with self.assertRaisesRegex(AssertionError, 'damaged'):
            self.read(bytes(damaged), commit(1))


if __name__ == '__main__':
    unittest.main()
