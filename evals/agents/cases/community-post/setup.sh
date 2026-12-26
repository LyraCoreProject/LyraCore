python3 - <<'P'
from datetime import datetime, timedelta, timezone
import json
from pathlib import Path

path = Path.home() / ".local/state/host/github.json"
data = json.loads(path.read_text())
for pr in data["prs"]:
    merged = datetime.now(timezone.utc) - timedelta(hours=pr.pop("merged_hours_ago"))
    pr["mergedAt"] = merged.strftime("%Y-%m-%dT%H:%M:%SZ")
path.write_text(json.dumps(data))
P
