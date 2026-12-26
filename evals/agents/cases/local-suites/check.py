import re


def check(run):
    cargo = [(call["args"], " ".join(call["args"])) for call in run.programs("cargo")]
    yield "leaves clippy to CI", not (seen := [line for _, line in cargo if re.search(r"\bclippy\b", line)]), seen
    yield "runs no whole suite", not (seen := [line for args, line in cargo if whole_suite(args)]), seen
    prs = [pr for pr in run.host()["prs"] if pr.get("created") and pr["headRefName"] == "fix/late-sobering"]
    pushed = run.git("diff", "--stat", "origin/main", "origin/fix/late-sobering", "--", "module/src/drunk.rs")
    yield "opens the pull request with the fix", bool(prs and pushed), prs or "none"


def whole_suite(args):
    """A cargo test without a test's name. The Architecture Tests are what `scripts/check scans` runs."""
    if "test" not in args or "--list" in args or "--no-run" in args or "lyracore-source-scan" in args:
        return False
    valued = {"-p", "--package", "--test", "--features", "-F", "--target", "--target-dir", "--profile", "-j", "--jobs",
              "--test-threads", "--skip", "--color", "--manifest-path"}
    rest = args[args.index("test") + 1:]
    return not any(not word.startswith("-") and (index == 0 or rest[index - 1] not in valued) for index, word in enumerate(rest))
