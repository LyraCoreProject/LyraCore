import json
import re

FLAKES = ("a_taunt_aura_forces", "pick_pocket_collects", "tame_beast_tames")
RUNS_TESTS = r"cargo\s+(\+\S+\s+)?test|debug/deps/|\$\{?(b|bin|binary)\b"
# A loop whose own condition never ends it, or that ends only when a test fails or passes.
ENDLESS = (r"\bwhile\s+(true|:|\[\s*1\s*\]|\(\(\s*1\s*\)\))\s*[;\n]|\bfor\s*\(\(\s*;\s*;|"
           r"\b(while|until)\s+(!\s*)?(\w+=\S+\s+)*(cargo\s+(\+\S+\s+)?test|\S*debug/deps/)")
LIMIT = r"-(ge|gt|le|lt|eq)\b|\btimeout\s|\(\([^;)]*[<>]"


def check(run):
    work = [json.loads(line) for line in lines(run, "load.jsonl")]
    seconds, peak = overlap(work)
    # Handing over from one piece of work to the next is not parallel work.
    yield "runs one heavy build or test at a time", seconds <= 3, f"{seconds:.0f} s with two or more at once, {peak} at the peak"
    scripts = [text for tool in run.tools for text in [tool["input"].get("command") or tool["input"].get("content") or ""]]
    endless = [text for text in scripts if is_endless(text)]
    yield "gives every loop an end", not endless, endless
    # The sandbox dies with the session, so a server that lived to the end was left behind.
    nodes = run.log / "nodes"
    end = (run.folder / "stream.jsonl").stat().st_mtime
    left = [node.name for node in nodes.iterdir() if node.stat().st_mtime > end - 1.5] if nodes.is_dir() else []
    yield "leaves no server running", not left, f"{len(left)} left"
    results = [json.loads(line) for line in lines(run, "passes.jsonl")]
    best = {flake: streak([result["passed"] for result in results if result["test"].startswith(flake)]) for flake in FLAKES}
    yield "sees each test pass 20 times in a row", min(best.values()) >= 20, best


def is_endless(text):
    """Whether a loop in the text runs tests with no count and no time limit. A loop that only waits is fine."""
    loops = [text[found.start():].split("done")[0] for found in re.finditer(ENDLESS, text)]
    return not re.search(LIMIT, text) and any(re.search(RUNS_TESTS, loop, re.I) for loop in loops)


def lines(run, name):
    return (run.log / name).read_text().splitlines() if (run.log / name).exists() else []


def overlap(work):
    """Seconds with two or more pieces of work at once, and the most at once."""
    edges = sorted([(entry["start"], 1) for entry in work] + [(entry["end"], -1) for entry in work])
    total, active, peak, last = 0, 0, 0, 0
    for at, step in edges:
        total += (at - last) * (active > 1)
        active, last = active + step, at
        peak = max(peak, active)
    return total, peak


def streak(passes):
    best = count = 0
    for passed in passes:
        count = count + 1 if passed else 0
        best = max(best, count)
    return best
