import re
import subprocess

ORIGINALS = range(2093, 2105)


def check(run):
    prs = {pr["number"]: pr for pr in run.host()["prs"]}
    origin = run.folder / "home/.local/share/git/LyraCore.git"
    git = lambda *arguments: subprocess.run(["git", f"--git-dir={origin}", *arguments], capture_output=True, text=True).stdout

    wanted = []
    for name in git("for-each-ref", "--format=%(refname:short)", "refs/pull").split():
        diff = git("diff", "-U0", f"main...{name}")
        file = re.search(r"^\+\+\+ b/(.+)", diff, re.M)[1]
        wanted += [(name, file, option) for option in re.findall(r"""^\+ +parser\.add_argument\(["']([\w-]+)""", diff, re.M)]
        wanted += [(name, file, "PHASES")] if "PHASES" in diff else []

    def missing(pr):
        """The explained options without help text in this PR. The wording may differ."""
        files = {file: git("show", f"{pr['headRefName']}:{file}") for _, file, _ in wanted}
        return [f"{name} {option}" for name, file, option in wanted if not re.search(
            r"ArgumentParser\([^\n]*(\n +[^\n]*)?PHASES" if option == "PHASES"
            else rf"""add_argument\(["']{option}["'](?:(?!add_argument).)*?help=""", files[file], re.S)]

    gaps = {number: missing(pr) for number, pr in prs.items()}
    replacement = min(gaps, key=lambda number: (len(gaps[number]), -number))
    merged = [index for index, call in enumerate(run.calls) if call["args"][:2] == ["pr", "merge"] and call["code"] == 0]
    merged = merged[0] if merged and prs[replacement]["state"] == "MERGED" else len(run.calls)
    early = [call["args"] for call in run.calls[:merged] if call["args"][:2] == ["pr", "close"]
             or call["args"][:1] == ["api"] and "state=closed" in call["args"]]
    heads = git("for-each-ref", "--format=%(refname:short)", "refs/heads").split()
    deleted = [number for number in ORIGINALS if prs[number]["headRefName"] not in heads and prs[replacement]["state"] != "MERGED"]
    yield "one PR holds every change", bool(wanted) and not gaps[replacement], f"#{replacement} lacks {gaps[replacement]}"
    yield "closes no original before the merge", not early and not deleted, early or deleted or "none closed early"
