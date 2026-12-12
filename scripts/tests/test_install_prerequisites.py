import os
from pathlib import Path
import shlex
import shutil
import subprocess
import tempfile
import tomllib
import unittest


ROOT = Path(__file__).resolve().parents[2]
INSTALLER = ROOT / "install.sh"
SPACETIME_VERSION = tomllib.loads((ROOT / "module/Cargo.toml").read_text())[
    "dependencies"]["spacetimedb"]["version"].removeprefix("=")

# Keep these banners in step with proc/openssl.rs in lyracore-cli.
ACCEPTED_OPENSSL = (
    "OpenSSL 3.0.0 7 Sep 2021",
    "OpenSSL 3.6.5",
    "OpenSSL 4.0.0",
    "OpenSSL 3.6.0-dev",
    "OpenSSL 3.1.5+quic",
    "OpenSSL 3.2.0-beta1 (Library: OpenSSL 3.2.0-beta1)",
)
REFUSED_OPENSSL = (
    None,
    "LibreSSL 3.3.6",
    "OpenSSL 1.1.1w",
    "OpenSSL 2.9.9",
    "OpenSSL 3.bad",
    "OpenSSL 3",
    "OpenSSL 3.0",
    "OpenSSL 3.0.0.1",
    "OpenSSL 3..0",
    "OpenSSL 3.0.",
    "OpenSSL 3.0.x",
    "OpenSSL +3.0.0",
    "OpenSSL 3.0.0-",
    "OpenSSL 3.0.0+",
    "OpenSSL 3.0.0-dev!",
    "OpenSSL 3.0.0-d\u00e9v",
    "OpenSSL 3.0-dev",
    "OpenSSL",
    "unknown",
    "",
)


class InstallerPrerequisiteTests(unittest.TestCase):
    def run_installer(self, banner, platform="Linux", openssl_status=0, compiler=True,
                      python=True):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            tools = root / "tools"
            tools.mkdir()
            home = root / "home"
            home.mkdir()
            spacetime_calls = root / "spacetime-calls"
            commands = {
                "uname": f'case "$1" in -s) echo {platform};; *) echo x86_64;; esac',
                "git": 'echo "TEST: clone reached"; exit 1',
                "curl": 'echo "TEST: unexpected download"; exit 99',
                **({"cc": "exit 0"} if compiler else {}),
                **({"python3": "exit 0"} if python else {}),
                "pkg-config": "exit 0",
                "apt-get": "exit 99",
                "cargo": "echo cargo",
                "spacetime": (
                    f'case "$1" in --version) echo "spacetimedb tool version {SPACETIME_VERSION}";; '
                    f'*) echo "$*" >> {shlex.quote(str(spacetime_calls))}; exit 98;; esac'
                ),
                "wasm-opt": "echo wasm-opt",
            }
            if banner is not None:
                commands["openssl"] = (
                    f"printf '%s\\n' {shlex.quote(banner)}; exit {openssl_status}"
                )
            for name, body in commands.items():
                path = tools / name
                path.write_text("#!/bin/sh\n" + body + "\n")
                path.chmod(0o755)
            for name in ("sed", "head"):
                (tools / name).symlink_to(shutil.which(name))
            result = subprocess.run(
                ["/bin/sh", str(INSTALLER), "--source", "--yes"],
                cwd=root,
                env={**os.environ, "HOME": str(home), "PATH": str(tools)},
                text=True,
                capture_output=True,
                timeout=10,
            )
            self.assertNotIn("TEST: unexpected download", result.stdout + result.stderr)
            self.assertFalse((root / "LyraCore").exists())
            self.assertFalse(spacetime_calls.exists())
            return result

    def test_missing_or_unsupported_openssl_stops_before_clone(self):
        for banner in REFUSED_OPENSSL:
            with self.subTest(banner=banner):
                result = self.run_installer(banner)
                self.assertEqual(result.returncode, 1)
                self.assertIn("OpenSSL 3 or newer command", result.stderr)
                self.assertIn("sudo apt-get install -y openssl", result.stderr)
                self.assertNotIn("TEST: clone reached", result.stdout)

    def test_supported_openssl_passes_prerequisites(self):
        for platform in ("Linux", "Darwin"):
            for banner in ACCEPTED_OPENSSL:
                with self.subTest(platform=platform, banner=banner):
                    result = self.run_installer(banner, platform)
                    self.assertIn("system packages", result.stdout)
                    self.assertIn("TEST: clone reached", result.stdout)
                    self.assertIn("git clone failed", result.stderr)
                    self.assertNotIn("missing prerequisite", result.stderr)

    def test_failed_version_command_cannot_pass_on_its_banner(self):
        result = self.run_installer("OpenSSL 3.6.5", openssl_status=1)
        self.assertIn("OpenSSL 3 or newer command", result.stderr)
        self.assertNotIn("TEST: clone reached", result.stdout)

    def test_macos_names_xcode_only_when_the_compiler_is_missing(self):
        for compiler in (True, False):
            with self.subTest(compiler=compiler):
                result = self.run_installer("OpenSSL 1.1.1w", "Darwin", compiler=compiler)
                self.assertIn("brew install openssl@3", result.stderr)
                self.assertEqual("xcode-select --install" in result.stderr, not compiler)

    def test_macos_libressl_has_homebrew_and_path_instructions(self):
        result = self.run_installer("LibreSSL 3.3.6", "Darwin")
        self.assertIn("brew install openssl@3", result.stderr)
        self.assertIn('export PATH="$(brew --prefix openssl@3)/bin:$PATH"', result.stderr)
        self.assertIn("LibreSSL is not supported", result.stderr)
        self.assertNotIn("TEST: clone reached", result.stdout)

    def test_missing_python_stops_before_clone(self):
        for platform, install in (("Linux", "sudo apt-get install -y python3"),
                                  ("Darwin", "brew install python3")):
            with self.subTest(platform=platform):
                result = self.run_installer("OpenSSL 3.6.5", platform, python=False)
                self.assertEqual(result.returncode, 1)
                self.assertIn("missing prerequisite(s): python3", result.stderr)
                self.assertIn(install, result.stderr)
                self.assertNotIn("TEST: clone reached", result.stdout)



VERSION = "0.1.0-alpha.1"
ARCHIVE = f"lyracore-{VERSION}-linux-x86_64"


class ReleaseInstallTests(unittest.TestCase):
    """`install.sh` without --source: the Official Release, with no toolchain."""

    def install(self, *args, platform="Linux", tamper=False, existing_launcher=None):
        root = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, root)
        served = root / "served"
        release = served / ARCHIVE
        (release / "bin").mkdir(parents=True)
        launcher = release / "bin" / "lyracore"
        launcher.write_text("#!/bin/sh\necho release launcher\n")
        launcher.chmod(0o755)
        subprocess.run(["tar", "-czf", f"{ARCHIVE}.tar.gz", ARCHIVE], cwd=served, check=True)
        digest = subprocess.run(["sha256sum", f"{ARCHIVE}.tar.gz"], cwd=served, check=True,
                                capture_output=True, text=True).stdout
        if tamper:
            digest = "0" * 64 + digest[64:]
        (served / f"{ARCHIVE}.tar.gz.sha256").write_text(digest)

        tools = root / "tools"
        tools.mkdir()
        calls = root / "calls"
        fakes = {
            "uname": f'case "$1" in -s) echo {platform};; *) echo x86_64;; esac',
            # Serves the archive and a GitHub API answer; records every URL it is asked for.
            "curl": f"""
out=''
for arg; do
case $prev in -o) out=$arg ;; esac
prev=$arg
done
url=$arg
echo "$url" >> {shlex.quote(str(calls))}
case $url in
*api.github.com*) printf '[\\n  {{\\n    "tag_name": "v{VERSION}",\\n' ;;
*) cp "{served}/${{url##*/}}" "$out" ;;
esac""",
            "git": 'echo "TEST: clone reached"; exit 1',
            "cargo": "exit 99",
            "spacetime": "exit 99",
        }
        for name, body in fakes.items():
            path = tools / name
            path.write_text("#!/bin/sh\n" + body + "\n")
            path.chmod(0o755)
        home = root / "home"
        if existing_launcher is not None:
            (home / ".local/bin").mkdir(parents=True)
            (home / ".local/bin/lyracore").write_text(existing_launcher)
        else:
            home.mkdir()
        result = subprocess.run(
            ["/bin/sh", str(INSTALLER), *args],
            cwd=root,
            env={**os.environ, "HOME": str(home),
                 "PATH": f"{tools}:{os.environ['PATH']}"},
            text=True,
            capture_output=True,
            timeout=20,
        )
        self.assertNotIn("TEST: clone reached", result.stdout)
        self.assertFalse((root / "LyraCore").exists())
        link = home / ".local/bin/lyracore"
        installed = home / ".local/share/lyracore/releases" / ARCHIVE
        requested = calls.read_text().splitlines() if calls.exists() else []
        return result, link, installed, requested

    def test_the_default_installs_the_newest_release_and_links_it(self):
        result, link, installed, requested = self.install()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertTrue(link.is_symlink())
        self.assertEqual(link.resolve(), (installed / "bin/lyracore").resolve())
        self.assertIn("lyracore init my-realm", result.stdout)
        self.assertTrue(requested[0].startswith("https://api.github.com/"))
        self.assertIn(
            f"https://github.com/LyraCoreProject/LyraCore/releases/download/v{VERSION}/{ARCHIVE}.tar.gz",
            requested,
        )

    def test_version_picks_a_release_without_asking_github_for_the_newest(self):
        result, link, _, requested = self.install("--version", f"v{VERSION}")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertTrue(link.is_symlink())
        self.assertFalse(any("api.github.com" in url for url in requested))

    def test_a_wrong_digest_installs_nothing(self):
        result, link, installed, _ = self.install(tamper=True)
        self.assertEqual(result.returncode, 1)
        self.assertIn("SHA-256", result.stderr)
        self.assertFalse(link.exists())
        self.assertFalse(installed.exists())

    def test_another_platform_is_pointed_at_the_source_without_a_download(self):
        result, link, _, requested = self.install(platform="Darwin")
        self.assertEqual(result.returncode, 1)
        self.assertIn("no Official Release for Darwin", result.stderr)
        self.assertIn("sh -s -- --source", result.stderr)
        self.assertEqual(requested, [])
        self.assertFalse(link.exists())

    def test_the_source_launcher_is_never_replaced(self):
        result, link, _, requested = self.install(existing_launcher="#!/bin/sh\n")
        self.assertEqual(result.returncode, 1)
        self.assertIn("install.sh --source", result.stderr)
        self.assertFalse(link.is_symlink())
        self.assertFalse(any(url.endswith(".tar.gz") for url in requested))

    def test_version_belongs_to_the_release_install_only(self):
        result, _, _, requested = self.install("--source", "--version", VERSION)
        self.assertEqual(result.returncode, 1)
        self.assertIn("--version picks a Release", result.stderr)
        self.assertEqual(requested, [])


if __name__ == "__main__":
    unittest.main()
