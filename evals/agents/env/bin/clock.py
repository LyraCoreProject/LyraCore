"""The pretend clock. It runs with real time, and a pretend wait moves it forward at once."""
from pathlib import Path
import time

STATE = Path.home() / ".local/state/host"


def skipped():
    path = STATE / "skipped"
    return float(path.read_text()) if path.exists() else 0


def now():
    started = STATE / "started"
    return round(time.time() - float(started.read_text()) + skipped(), 1) if started.exists() else 0


def skip(seconds):
    (STATE / "skipped").write_text(str(skipped() + seconds))
