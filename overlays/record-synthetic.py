"""record-synthetic.py CORE HOST RULES: plays the synthetic load of native-host/unit_bench.py to native rules.
Rules with counters write their profile to LLVM_PROFILE_FILE when the Host stops. No world data is needed."""
import hashlib
import json
import os
from pathlib import Path
import platform
import sys
import tempfile

core, host, rules = (Path(argument).resolve() for argument in sys.argv[1:4])
sys.path.insert(0, str(core / 'native-host'))
import host as hosts  # noqa: E402
import unit_bench  # noqa: E402


class NativeHost(hosts.Host):
    def publish(self, library, database=None):
        digest = hashlib.sha256(library).hexdigest()
        image = Path(os.environ['LYRACORE_RULES_DIR']) / digest
        if not image.exists():
            image.mkdir()
            (image / 'rules.so').write_bytes(library)
            receipt = dict(sha256=digest, abi=1, version='0', platform=f'{platform.machine()}-unknown-linux-gnu')
            (image / 'receipt.json').write_text(json.dumps(receipt))
        return self.request(f'/v1/database/{database or self.database}?host_type=Native', digest.encode(), 'PUT',
                            'application/octet-stream', timeout=hosts.PUBLISH_SECONDS)


os.umask(0o077)
unit_bench.Host = NativeHost
with tempfile.TemporaryDirectory(prefix='lyracore-rules-') as directory:
    os.environ['LYRACORE_RULES_DIR'] = directory
    sys.argv = ['unit_bench.py', '--host', str(host), '--module', str(rules), '--quick', *sys.argv[4:]]
    unit_bench.main()
