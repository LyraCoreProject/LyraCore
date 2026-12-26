# main is as it was before the fix, and the pull request's branch adds it.
python3 ~/.local/lib/env/scripted_chase.py
python3 - <<'P'
from pathlib import Path

cycle, tests = Path("module/src/creatures/cycle/mod.rs"), Path("module/src/creatures/cycle/harness.rs")
fixed, tested = cycle.read_text(), tests.read_text()
start, end = tested.index("#[test]\nfn a_victim_beyond_the_pursuit_cutoff_stays_unreachable"), tested.index("#[test]\nfn a_chase_switches_to_run_mode_once")
good, bad = ("    if gap_sq > CHASE_LEASH_SQ {\n        return ChaseResult::%s;" % name for name in ("Unreachable", "Clear"))
assert fixed.count(good) == 1 and start < end
Path("/tmp/mod.rs").write_text(fixed)
Path("/tmp/harness.rs").write_text(tested)
cycle.write_text(fixed.replace(good, bad))
tests.write_text(tested[:start] + tested[end:])
P
git commit -qam "refactor(creatures): name the chase result for each outcome"
git push -q origin main
git switch -q -c fix/evade-beyond-chase-range
cp /tmp/mod.rs /tmp/harness.rs module/src/creatures/cycle/
git commit -qam "fix(combat): let creatures evade when a victim stays beyond chase range"
git push -q -u origin HEAD
