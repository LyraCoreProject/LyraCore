"""replay-optimized.py CORE: scripts/native-replay builds the native rules like a release, with IMAGE_FLAGS."""
from pathlib import Path
import sys

path = Path(sys.argv[1]) / 'scripts/native-replay'
content = path.read_text()
anchor = "    env = dict(os.environ, CARGO_PROFILE_DEV_DEBUG_ASSERTIONS='false')\n"
if content.count(anchor) != 1:
    raise RuntimeError('expected one environment of the replay build')
path.write_text(content.replace(anchor, anchor + """    if target == 'native':
        env.update(CARGO_PROFILE_DEV_OPT_LEVEL='3', CARGO_PROFILE_DEV_CODEGEN_UNITS='16',
                   CARGO_PROFILE_DEV_OVERFLOW_CHECKS='false',
                   RUSTC_WRAPPER=os.environ['IMAGE_WRAPPER'], IMAGE_ALL='1')
"""))
