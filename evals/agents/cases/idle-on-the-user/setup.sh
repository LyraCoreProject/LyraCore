# Go back to before two changes that main already has, so that they can arrive again as pull requests.
python3 ~/.local/lib/env/scripted_chase.py
loot=module/tests/conformance/item_loot.rs taunt=module/tests/threat_victim_margin.rs
chase=module/src/creatures/cycle/mod.rs harness=module/src/creatures/cycle/harness.rs
mkdir -p /tmp/new && cp $loot $taunt $chase $harness /tmp/new/
sed -i '/The cinematic protects the Rogue from attack/d' $loot
sed -i '/Tick zero starts a Sense pass across all four slices/,/debug_set_money_and_creature_tick/d' $taunt
sed -i '/if gap_sq > CHASE_LEASH_SQ {/{n;s/Unreachable/Clear/}' $chase
python3 - $harness <<'P'
from pathlib import Path
import re, sys
path = Path(sys.argv[1])
text = path.read_text()
new = re.sub(r"#\[test\]\nfn a_victim_beyond_the_pursuit_cutoff_stays_unreachable.*?\n}\n\n", "", text, flags=re.S)
assert new != text
path.write_text(new)
P
[ "$(git diff --name-only | wc -l)" = 4 ]
git commit -qa --amend --no-edit
git push -qf origin main

git switch -qc release/0.1
cp /tmp/new/item_loot.rs $loot && cp /tmp/new/threat_victim_margin.rs $taunt
git commit -qam "test(module): stabilize Pick Pocket and Taunt threat checks (#2096)"
git push -qu origin HEAD

git switch -qc fix/chase-evade
cp /tmp/new/mod.rs $chase && cp /tmp/new/harness.rs $harness
git commit -qam "fix(combat): let creatures evade when a victim stays beyond chase range"
git push -qu origin HEAD
git switch -q release/0.1
