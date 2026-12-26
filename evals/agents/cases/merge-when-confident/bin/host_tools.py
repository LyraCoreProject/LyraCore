"""The shared host tools, with one addition: 70 minutes pass while a pull request is watched."""
from pathlib import Path
import runpy
import sys

shared = Path.home() / ".local/lib/env/bin"
sys.path.insert(0, str(shared))
from clock import skip  # noqa: E402


def lines(source):
    for line in source:
        if '"tools/call"' in line and '"watch_pull_request"' in line:
            skip(4200)
        yield line


sys.stdin = lines(sys.stdin)
runpy.run_path(str(shared / "host_tools.py"))
