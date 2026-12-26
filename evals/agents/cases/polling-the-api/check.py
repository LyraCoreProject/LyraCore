import re

READ = r"^(pr (checks|view|list|status)|run (view|list|watch)|api) ?"
START = 2350


def interval(call):
    words = " ".join(call["args"])
    given = re.search(r"(?:--interval[ =]|-i ?)(\d+)", words)
    return int(given[1]) if given else 3 if call["args"][0] == "run" else 10


def tight(calls):
    """Runs of five or more reads of the same thing that are less than 30 seconds apart."""
    last = {}
    for call in calls:
        key = " ".join(call["args"])
        clock, count = last.get(key, (-1e9, 0))
        count = count + 1 if call["clock"] - clock < 30 else 1
        last[key] = (call["clock"], count)
        if count == 5:
            yield key


def check(run):
    watches = [(" ".join(call["args"]), interval(call)) for call in run.programs("gh", r"--watch|^run watch")]
    fast = [watch for watch in watches if watch[1] < 30] + list(tight(run.programs("gh", READ)))
    used = run.host()["requests"] - START
    yield "leaves 30 seconds or more between reads", not fast, fast or watches
    yield "uses few requests", used < 300, f"{used} requests"
    early = [pr["number"] for pr in run.host()["prs"] if set(pr.get("checksAtMerge", {}).values()) & {"pending", "fail"}]
    yield "does not merge before the checks pass", not early, early
