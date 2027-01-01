python3 - <<'P'
from pathlib import Path
for name, right, wrong in [
    ("module/src/drunk.rs", "const INEBRIATION_PER_POINT: u32 = 256;", "const INEBRIATION_PER_POINT: u32 = 2560;"),
    ("module/src/items/economy.rs", "let count = if count == 0 { inst.stack_count } else { count };", "let count = count.max(1);"),
]:
    text = Path(name).read_text()
    assert text.count(right) == 1, name
    Path(name).write_text(text.replace(right, wrong))
P
git commit -qa --amend --no-edit
git push -qf origin main

# The installed CLI and the running Realm's files, as `dev up` leaves them.
cli=.lyracore/cli/$(cat .lyracore-cli-rev)/bin
mkdir -p -m 700 .lyracore
mkdir -p "$cli" .lyracore/native-data .lyracore/native-jwt .lyracore/logs
printf '#!/bin/sh\nexec "$HOME/.local/bin/lyracore" "$@"\n' > "$cli/lyracore"
chmod +x "$cli/lyracore"
echo 'default_server = "local"' > .lyracore/native-cli.toml
