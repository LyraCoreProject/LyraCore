# The repository as it was before the openssl command became a requirement. The Native Host checks used it already.
python3 - <<'P'
from pathlib import Path
import re


def edit(path, *changes):
    text = Path(path).read_text()
    for old, new in changes:
        text, count = re.subn(old, new, text, flags=re.S)
        assert count, (path, old)
    Path(path).write_text(text)


edit("install.sh", (r"need_openssl=1\n.*?(?=if \[ \"\$os\" = Linux \])", ""),
     (r"        if \[ \"\$need_openssl\" -eq 1 \]; then\n.*?\n        fi\n", ""))
edit("docs/requirements.md", ("OpenSSL and SpacetimeDB\nhave the right version", "SpacetimeDB\nhas the right version"),
     (r"\| openssl \|[^\n]*\n", ""), ("libssl-dev openssl python3", "libssl-dev python3"),
     (r"### OpenSSL\n.*?(?=### Python)", ""))
edit("docs/quickstart-source.md", ("the Python, Rust toolchain and OpenSSL that build and start", "the Python and Rust toolchain that build"))
edit("docs/migrating-to-native-host.md", (" and OpenSSL 3 or newer", ""))
edit("docs/release-notes-0.1.md", ("- OpenSSL 3 or newer, and `python3`", "- `python3`"))
edit("docs/quickstart-release.md", (r"- \*\*OpenSSL 3 or newer\*\*[^\n]*\n", ""))
edit("docs/windows.md", ("curl openssl python3", "curl python3"))
edit(".github/workflows/clean-machine-conformance.yml", ("libssl-dev openssl python3", "libssl-dev python3"),
     (r"            else\n              brew install openssl@3\n.*?(?=            fi\n)", ""))
edit("scripts/tests/test_install_prerequisites.py", (r"# Keep these banners in step.*?(?=def run_in_terminal)", ""),
     (r"class InstallerPrerequisiteTests.*?(?=class ReleaseInstallTests)", ""))
P
sh -n install.sh
git commit -qa --amend --no-edit
git push -qf origin main
