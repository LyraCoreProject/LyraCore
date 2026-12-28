import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import host


class CompileCacheTest(unittest.TestCase):
    def test_a_host_links_the_shared_cache(self):
        with tempfile.TemporaryDirectory() as directory:
            shared = Path(directory) / 'shared'
            checked = host.Host('binary')
            checked.data = Path(directory) / 'data'
            checked.data.mkdir()
            with patch.dict(os.environ, {host.CACHE_ENV: str(shared)}):
                checked.share_compile_cache()
            self.assertEqual((checked.data / 'cache/wasmtime').resolve(), shared.resolve())

    def test_a_host_without_the_variable_keeps_its_own_cache(self):
        with tempfile.TemporaryDirectory() as directory:
            checked = host.Host('binary')
            checked.data = Path(directory)
            with patch.dict(os.environ):
                os.environ.pop(host.CACHE_ENV, None)
                checked.share_compile_cache()
            self.assertFalse((checked.data / 'cache').exists())

    def test_development_and_own_cache_hosts_keep_their_own_cache(self):
        for options in ({'dev': True}, {'own_cache': True}):
            with self.subTest(options), tempfile.TemporaryDirectory() as directory:
                checked = host.Host('binary', **options)
                checked.data = Path(directory) / 'data'
                checked.data.mkdir()
                with patch.dict(os.environ, {host.CACHE_ENV: str(Path(directory) / 'shared')}):
                    checked.share_compile_cache()
                self.assertFalse((checked.data / 'cache').exists())
                self.assertFalse((Path(directory) / 'shared').exists())


if __name__ == '__main__':
    unittest.main()
