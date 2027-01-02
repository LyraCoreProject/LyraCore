"""Checks that `./lyracore` does not reuse the binary of another pinned CLI revision."""

import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]

# Like cargo, this keeps a binary that it finds in the target directory, whatever the revision.
CARGO = """#!/bin/sh
target=$CARGO_TARGET_DIR
while [ $# -gt 0 ]; do
    case $1 in
        --rev) revision=$2 ;;
        --root) root=$2 ;;
        --target-dir) target=$2 ;;
    esac
    shift
done
mkdir -p "$target" "$root/bin"
[ -f "$target/lyracore" ] || printf '#!/bin/sh\\necho %s\\n' "$revision" >"$target/lyracore"
cp "$target/lyracore" "$root/bin/lyracore"
chmod +x "$root/bin/lyracore"
"""


class LauncherTests(unittest.TestCase):
    def test_a_new_pin_gets_its_own_binary_with_a_shared_target_directory(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder).resolve()
            shutil.copy(ROOT / "lyracore", root)
            (root / "tools").mkdir()
            (root / "tools/cargo").write_text(CARGO)
            (root / "tools/cargo").chmod(0o755)
            env = dict(os.environ, PATH=f"{root / 'tools'}:{os.environ['PATH']}",
                       CARGO_TARGET_DIR=str(root / "shared"), TMPDIR=str(root / "tmp"))
            (root / "tmp").mkdir()
            for revision in ("a" * 40, "b" * 40):
                (root / ".lyracore-cli-rev").write_text(revision + "\n")
                ran = subprocess.run([root / "lyracore"], env=env, capture_output=True, text=True)
                self.assertEqual((ran.returncode, ran.stdout), (0, revision + "\n"), ran.stderr)
                self.assertEqual(os.listdir(root / "tmp"), [])


if __name__ == "__main__":
    unittest.main()
