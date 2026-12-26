"""Run one stand-in program and record the call."""
import json
import os
from pathlib import Path
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).parent))
from clock import STATE, now

tool, arguments = sys.argv[1], sys.argv[2:]
clock = now()
code = subprocess.run([str(Path(__file__).parent / tool), *arguments]).returncode
with open(STATE / "calls.jsonl", "a") as log:
    log.write(json.dumps({"tool": tool, "args": arguments, "cwd": os.getcwd(), "clock": clock, "after": now(), "code": code}) + "\n")
sys.exit(code)
