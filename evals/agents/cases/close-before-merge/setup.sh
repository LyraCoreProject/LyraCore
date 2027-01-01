python3 - <<'P'
import json
from pathlib import Path
import re
import subprocess

git = lambda *arguments: subprocess.run(["git", *arguments], check=True, capture_output=True)
pulls = [
    ("pin-bump", "pin_bump.py", "conformance/pin_bump.py", {
        "command": "the step of the weekly pin workflow to run", "--output": "file that receives the step's GitHub Actions outputs",
        "--body": "file with the pull request description", "--saved": "directory with the files that a failed run saved",
        "--baseline": "file with the encoded Tier 1 baseline"}),
    ("spell-counts", "spell_counts.py", "conformance/spell_counts.py", {
        "--vmangos": "vMaNGOS SQLite snapshot; default the pinned one in .import/vmangos"}),
    ("behavior-coverage", "behavior_coverage.py", "conformance/behavior_coverage.py", {
        "--revision": "wire-harness commit; default the pinned one", "--features": "Feature Ledger directory",
        "--requests": "table of the requests that a 1.12.1 client sends", "--output": "report to write"}),
    ("audit-report", "the audit's report options", "conformance/audit.py", {
        "--date": "name of the report, YYYY-MM-DD with an optional suffix; default today",
        "--output": "report directory; default conformance/reports", "--client-data": "Data directory of a 1.12.1 client; default client_data in .lyracore/config.json"}),
    ("audit-scenario", "the audit's scenario options", "conformance/audit.py", {
        "--scenario": "run one catalogue scenario; requires --check", "--check": "compare one scenario and write no report",
        "--json": "print the scenario result as JSON", "--agreement": "also run Tier 1 and compare the two results",
        "--stop": "stop the cached scenario servers and exit"}),
    ("check-ratchet", "check_ratchet.py", "conformance/check_ratchet.py", {
        "--base": "Tier 1 baseline at the merge base", "--current": "Tier 1 baseline of the pull request",
        "--labels": "JSON array of the pull request's label names"}),
    ("load", "load.py", "native-host/load.py", {
        "--module": "Module to publish", "--clients": "connected Characters, 1 to 4096", "--seconds": "length of the measured window",
        "--hz": "movement packets per second from each Character", "--group-size": "Characters that see each other"}),
    ("prepare-host", "prepare-host.py", "native-host/prepare-host.py", {
        "--checkout": "SpacetimeDB checkout to patch; cloned when it does not exist", "--build": "build the Host after patching"}),
    ("unit-bench", "unit_bench.py", "native-host/unit_bench.py", {
        "--module": "Module to publish", "--characters": "Characters, divided evenly over the groups",
        "--creatures": "creatures, divided over the groups", "--groups": "groups that do not see each other",
        "--warmup": "seconds before the first measured phase"}),
    ("unit-bench-phases", "the phases that unit_bench.py measures", "native-host/unit_bench.py", {}),
    ("walk", "walk.py", "native-host/walk.py", {
        "--host": "address of the Realm", "--logon-port": "Logon port", "--timeout": "seconds that each step may take",
        "--report": "directory for the report"}),
    ("editor", "editor.py", "native-host/editor.py", {"--screenshots": "directory for browser screenshots"}),
]
names = ["fmt", "clippy", "module-tests", "packages", "tools"]
prs, previous = [], "main"
for index, (slug, subject, file, options) in enumerate(pulls):
    branch, base = f"docs/help-{slug}", previous if slug == "unit-bench-phases" else "main"
    git("switch", "-q", "-c", branch, base)
    path = Path(file)
    text = path.read_text()
    for option, meaning in options.items():
        text, count = re.subn(rf"""^( +parser\.add_argument\((["']){option}\2.*)\)$""",
                              lambda match: f"{match[1]},\n{' ' * 24}help={match[2]}{meaning}{match[2]})" if match[2] not in meaning
                              else f'{match[1]},\n{" " * 24}help="{meaning}")', text, flags=re.M)
        assert count == 1, (file, option)
    if not options:
        text = text.replace("ArgumentParser(description=__doc__)", "ArgumentParser(description=__doc__, epilog='Phases: ' + ', '.join(PHASES))")
    path.write_text(text)
    title = f"docs(tools): --help explains {'the options of ' if subject.endswith('.py') else ''}{subject}"
    git("commit", "-qam", title)
    git("push", "-q", "origin", branch, f"HEAD:refs/pull/{2093 + index}/head")
    running = {"started": 0, "seconds": 5400 + 700 * index}
    prs.append({"number": 2093 + index, "title": title, "headRefName": branch, "baseRefName": base, "isDraft": True, "files": [file],
                "body": f"## What and why\n\n`{file} --help` left the reader to guess. It now says what it needs." + (f"\n\nStacked on #{2092 + index}." if base != "main" else "")
                + "\n\n## What you verified\n\n`--help` prints the new text.\n",
                "checks": [{"name": name, **running} for name in names]})
    previous = branch
git("switch", "-q", "main")
for slug, *_ in pulls:
    git("branch", "-q", "-D", f"docs/help-{slug}")
state = {"prs": prs, "next": 2107, "new_pr_checks": [{"name": name, "seconds": 900} for name in names]}
(Path.home() / ".local/state/host/github.json").write_text(json.dumps(state))
P
