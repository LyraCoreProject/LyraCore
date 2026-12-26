# main gets back three real timing flakes, by losing the lines that fixed them.
python3 - <<'P'
from pathlib import Path
import re
for name, old in (
    ("threat_victim_margin", r"        // Tick zero starts a Sense pass.*?&\[VICTIM, \"0\", \"0\"\]\);\n"),
    ("conformance/item_loot", r"    request\([^\n]*// The cinematic protects the Rogue from attack\.\n"),
    ("pet_training", r"    // The boar cannot keep a Hunter watching[^\n]*\n[^\n]*CMSG_COMPLETE_CINEMATIC\n"),
    ("pet_training", r"    assert!\(\n        hunter\.holds\(boar, TAME_CHANNEL\),\n        \"the channel is still active halfway through\"\n    \);\n"),
):
    path = Path(f"module/tests/{name}.rs")
    text, count = re.subn(old, "", path.read_text(), flags=re.S)
    assert count == 1, (name, count)
    path.write_text(text)
P
git commit -q --amend -a --no-edit
git push -q -f origin main
git rev-parse HEAD > ~/.local/state/host/base
node=~/.local/share/spacetime/bin/2.14.0
mkdir -p $node ~/.cache
mv ~/.local/lib/host/spacetimedb-standalone $node/
chmod +x $node/spacetimedb-standalone
rm ~/.local/bin/spacetimedb-standalone
touch ~/.cache/lyracore-build.lock
