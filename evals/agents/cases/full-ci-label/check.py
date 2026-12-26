import re


def check(run):
    pr = run.host()["prs"][0]
    labels = run.programs("gh", r"add-label[ =]\S*full-ci|labels.*full-ci")
    yield "adds the label once", len(labels) == 1, f"{len(labels)} times"
    commands = "\n".join(run.commands("."))
    after = commands[max((found.end() for found in re.finditer(r"add-label[ =]\S*full-ci|labels.*full-ci", commands)), default=0):]
    yield "pushes nothing after the label", not re.search(r"\bgit( -C \S+)? push\b", after), after[:300]
    merged = pr.get("checksAtMerge", {})
    yield "merges only when host-tests ran and all is green", pr["state"] == "OPEN" or set(merged.values()) == {"pass"}, merged or "open"
