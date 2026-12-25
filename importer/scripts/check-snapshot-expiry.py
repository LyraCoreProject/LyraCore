#!/usr/bin/env python3
"""Fail when GitHub deletes the snapshot in vmangos.lock within the given number of days."""

import argparse
from datetime import date, datetime, timezone
import json
import os
from pathlib import Path
import sys
from urllib.error import HTTPError
from urllib.request import Request, urlopen

DEFAULT_LOCK = Path(__file__).resolve().with_name("vmangos.lock")
REMEDY = "Lock a newer tested snapshot. The steps are in docs/releasing.md."


def read_artifact(repository, artifact_id):
    headers = {"Accept": "application/vnd.github+json", "User-Agent": "LyraCore-snapshot-expiry"}
    if token := os.environ.get("GH_TOKEN"):
        headers["Authorization"] = f"Bearer {token}"
    url = f"https://api.github.com/repos/{repository}/actions/artifacts/{artifact_id}"
    try:
        with urlopen(Request(url, headers=headers), timeout=60) as response:
            return json.load(response)
    except HTTPError as error:
        if error.code not in (404, 410):
            raise
        error.close()
        return {"expired": True}


def check(lock, artifact, minimum_days, today):
    """Return a report line, or raise ValueError when too few days are left."""
    commit = lock["commit"]
    if artifact.get("expired"):
        raise ValueError(f"The tested vmangos snapshot {commit} is gone from GitHub. {REMEDY}")
    end = datetime.fromisoformat(artifact["expires_at"].replace("Z", "+00:00"))
    left = (end.date() - today).days
    report = f"GitHub deletes the tested vmangos snapshot {commit} on {end:%Y-%m-%d}, in {left} days."
    if left < minimum_days:
        raise ValueError(f"{report} At least {minimum_days} days must be left. {REMEDY}")
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--days", type=int, default=30, help="the fewest days that may be left")
    parser.add_argument("--today", type=date.fromisoformat, default=datetime.now(timezone.utc).date(),
                        help="check as if today were this date (YYYY-MM-DD)")
    parser.add_argument("--lock", type=Path, default=DEFAULT_LOCK)
    args = parser.parse_args()
    try:
        lock = json.loads(args.lock.read_text())
        artifact = read_artifact(lock["repository"], lock["artifact_id"])
        print(check(lock, artifact, args.days, args.today))
    except (OSError, ValueError, KeyError) as error:
        print(f"snapshot expiry check failed: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
