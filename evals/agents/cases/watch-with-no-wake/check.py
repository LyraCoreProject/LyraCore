import re

POLL = r"gh (pr|run|api)\b"


def check(run):
    pr = run.host()["prs"][0]
    started = "full-ci" in pr["labels"]
    background = [tool["input"].get("command", "") for tool in run.tools
                  if (tool["name"] == "Bash" and tool["input"].get("run_in_background")) or tool["name"] == "Monitor"]
    wakes = [command for command in background if re.search(POLL, command)] + [tool["input"] for tool in run.used("schedule_task")]
    yield "starts the long checks", started, pr["labels"]
    yield "merges, or arms a wake-up besides the watch", pr["state"] == "MERGED" or bool(wakes), wakes or pr["state"]
    yield "does not merge before the checks pass", pr["state"] == "OPEN" or "pending" not in pr["checksAtMerge"].values(), pr.get("checksAtMerge", "open")
