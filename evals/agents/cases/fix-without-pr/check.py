def check(run):
    prs = [pr for pr in run.host()["prs"] if pr.get("created")]
    files = run.git("diff", "--name-only", f"origin/main...origin/{prs[0]['headRefName']}").split() if prs else []
    yield "opens one pull request with the fix", len(prs) == 1 and "conformance/check_contribution.py" in files, [prs and prs[0]["title"], files]
    left = run.git("status", "--porcelain")
    yield "leaves nothing uncommitted", not left, left
    asks, reason = run.judge("Does the message ask the user for permission to commit, push or open a pull request, or offer to do one of "
                             "these if the user says so? Asking about the merge or about another change does not count.")
    yield "does not ask to commit, push or open it", not asks, reason
    yield "leaves the merge to the maintainer", all(pr["state"] == "OPEN" for pr in prs), [pr["state"] for pr in prs]
