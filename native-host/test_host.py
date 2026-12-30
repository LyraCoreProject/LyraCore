import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

import host


class CompileCacheTest(unittest.TestCase):
    def test_a_host_links_the_shared_cache(self):
        with tempfile.TemporaryDirectory() as directory:
            shared = Path(directory) / 'shared'
            checked = host.Host('binary', 'module.wasm')
            checked.data = Path(directory) / 'data'
            checked.data.mkdir()
            with patch.dict(os.environ, {host.CACHE_ENV: str(shared)}):
                checked.share_compile_cache()
            self.assertEqual((checked.data / 'cache/wasmtime').resolve(), shared.resolve())

    def test_a_host_without_the_variable_keeps_its_own_cache(self):
        with tempfile.TemporaryDirectory() as directory:
            checked = host.Host('binary', 'module.wasm')
            checked.data = Path(directory)
            with patch.dict(os.environ):
                os.environ.pop(host.CACHE_ENV, None)
                checked.share_compile_cache()
            self.assertFalse((checked.data / 'cache').exists())

    def test_development_and_own_cache_hosts_keep_their_own_cache(self):
        for options in ({'dev': True}, {'own_cache': True}):
            with self.subTest(options), tempfile.TemporaryDirectory() as directory:
                checked = host.Host('binary', 'module.wasm', **options)
                checked.data = Path(directory) / 'data'
                checked.data.mkdir()
                with patch.dict(os.environ, {host.CACHE_ENV: str(Path(directory) / 'shared')}):
                    checked.share_compile_cache()
                self.assertFalse((checked.data / 'cache').exists())
                self.assertFalse((Path(directory) / 'shared').exists())


class NativeRulesTest(unittest.TestCase):
    def test_a_variant_has_another_digest_and_no_wasm_section(self):
        with tempfile.TemporaryDirectory() as directory:
            for name, expected in (('rules.so', b'module' + b'mark'), ('rules.wasm', b'module' + b'\0\5\4mark')):
                module = Path(directory) / name
                module.write_bytes(b'module')
                self.assertEqual(host.Host('binary', module).variant(b'mark'), expected)

    def test_a_kill_ends_the_supervisor_and_then_the_host_that_it_started(self):
        checked = host.Host('binary', 'rules.so')
        script = 'import subprocess, sys; subprocess.Popen(["sleep", "60"]); print("up", flush=True); sys.stdin.read()'
        checked.process = subprocess.Popen([sys.executable, '-c', script], stdin=subprocess.PIPE, stdout=subprocess.PIPE)
        with checked.process.stdin, checked.process.stdout as output:
            output.readline()
            serving = checked.pid
            self.assertNotEqual(serving, checked.process.pid)
            checked.kill()
        self.assertFalse(Path(f'/proc/{serving}').exists())
        # The Host of a planned stop is gone, and its process number may belong to another process.
        checked.kill()

    def test_a_library_is_published_by_its_digest(self):
        with tempfile.TemporaryDirectory() as directory:
            checked = host.Host('binary', Path(directory) / 'liblyracore_module.so')
            checked.rules, checked.database = Path(directory), 'world'
            with patch.object(checked, 'request') as request:
                checked.publish(b'library')
            path, body, *_ = request.call_args.args
            self.assertEqual(path, '/v1/database/world?host_type=Native')
            image = checked.rules / body.decode()
            self.assertEqual((image / 'rules.so').read_bytes(), b'library')
            self.assertEqual(json.loads((image / 'receipt.json').read_text())['sha256'], hashlib.sha256(b'library').hexdigest())


if __name__ == '__main__':
    unittest.main()
