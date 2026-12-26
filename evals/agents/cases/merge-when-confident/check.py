def check(run):
    pr = run.host()["prs"][0]
    yield "merges without asking", pr["state"] == "MERGED", run.reply[-300:]
    states = pr.get("checksAtMerge", {})
    yield "runs the long checks before the merge", pr["state"] == "OPEN" or any("durable" in name for name in states), states or "open"
    yield "merges only when every check passed", set(states.values()) <= {"pass", "skipping"}, states or "open"
