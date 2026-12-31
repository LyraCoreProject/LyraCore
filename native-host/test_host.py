import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

import host


class NativeRulesTest(unittest.TestCase):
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
