import json
import os
from pathlib import Path
import pty
import select
import shlex
import shutil
import signal
import subprocess
import tempfile
import time
import tomllib
import types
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


def run_in_terminal(argv, cwd, env, typed, timeout=20):
    """Runs `argv` with a terminal of its own and types `typed` into it.

    The terminal carries both output streams, so the result has them in `stdout`.
    """
    pid, terminal = pty.fork()
    if pid == 0:
        os.chdir(cwd)
        os.execve(argv[0], argv, env)
    os.write(terminal, typed.encode())
    output = b""
    deadline = time.monotonic() + timeout
    while True:
        ready, _, _ = select.select([terminal], [], [], max(0, deadline - time.monotonic()))
        if not ready:
            os.kill(pid, signal.SIGKILL)
            break
        try:
            chunk = os.read(terminal, 4096)
        except OSError:
            # Linux reports the far end closing as an error, not as end of file.
            break
        if not chunk:
            break
        output += chunk
    _, status = os.waitpid(pid, 0)
    os.close(terminal)
    return types.SimpleNamespace(
        returncode=os.waitstatus_to_exitcode(status),
        stdout=output.decode(errors="replace").replace("\r\n", "\n"),
        stderr="",
    )


VERSION = "0.1.0-alpha.1"
FULL_VERSION = "0.1.0"
NEWER_PRERELEASE = "0.2.0-alpha.1"
ARCHIVE = f"lyracore-{VERSION}-linux-x86_64"


def api_response(value, status):
    body = shlex.quote(json.dumps(value, indent=2))
    return f"printf '%s\\n%s' {body} {status}"


def release_responses(stable=False, published=True):
    latest = api_response({"tag_name": f"v{FULL_VERSION}"}, 200) if stable else api_response({}, 404)
    newest = NEWER_PRERELEASE if stable else VERSION
    listed = api_response([{"tag_name": f"v{newest}"}] if published else [], 200)
    return latest, listed


class InstallerPrerequisiteTests(unittest.TestCase):
    def run_installer(self, banner, platform="Linux", openssl_status=0, compiler=True,
                      python=True, version="v0.1.0-alpha.7", stable=False, prerelease=False):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            tools = root / "tools"
            tools.mkdir()
            home = root / "home"
            home.mkdir()
            spacetime_calls = root / "spacetime-calls"
            latest, listed = release_responses(stable)
            curl = f"""
for url; do :; done
case $url in
*/releases/latest) {latest} ;;
*api.github.com*) {listed} ;;
*) echo "TEST: unexpected download"; exit 99 ;;
esac
""" if version is None else 'echo "TEST: unexpected download"; exit 99'
            commands = {
                "uname": f'case "$1" in -s) echo {platform};; *) echo x86_64;; esac',
                "git": 'if [ "$1" = ls-remote ]; then echo "TEST: tag $*" >&2; exit 0; fi; echo "TEST: clone reached"; exit 1',
                "curl": curl,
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
            for name in ("sed", "head", "tail"):
                (tools / name).symlink_to(shutil.which(name))
            flags = ["--source", "--yes"]
            if version is not None:
                flags += ["--version", version]
            if prerelease:
                flags.append("--prerelease")
            result = subprocess.run(
                ["/bin/sh", str(INSTALLER), *flags],
                cwd=root,
                env={**os.environ, "HOME": str(home), "PATH": str(tools)},
                text=True,
                capture_output=True,
                timeout=10,
                # No terminal of the test runner's may answer a prompt.
                start_new_session=True,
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

    def test_source_version_selects_the_exact_tag_without_a_release_api_request(self):
        result = self.run_installer(ACCEPTED_OPENSSL[0])
        self.assertIn("refs/tags/v0.1.0-alpha.7", result.stderr)

    def test_source_uses_the_same_release_selection(self):
        for stable, prerelease, expected in (
            (False, False, VERSION),
            (True, False, FULL_VERSION),
            (True, True, NEWER_PRERELEASE),
        ):
            with self.subTest(stable=stable, prerelease=prerelease):
                result = self.run_installer(
                    ACCEPTED_OPENSSL[0], version=None, stable=stable, prerelease=prerelease
                )
                self.assertIn(f"refs/tags/v{expected}", result.stderr)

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



class ReleaseInstallTests(unittest.TestCase):
    """`install.sh` for the Official Release, with no toolchain, and its question.

    `typed` runs the installer on a terminal and types that text; without it there is no terminal.
    """

    def install(self, *args, platform="Linux", tamper=False, existing_launcher=None, typed=None,
                checkout_exists=False, published=True, stable=False, archive_version=VERSION):
        root = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, root)
        if checkout_exists:
            (root / "LyraCore").mkdir()
        served = root / "served"
        archive = f"lyracore-{archive_version}-linux-x86_64"
        release = served / archive
        (release / "bin").mkdir(parents=True)
        launcher = release / "bin" / "lyracore"
        launcher.write_text("#!/bin/sh\necho release launcher\n")
        launcher.chmod(0o755)
        subprocess.run(["tar", "-czf", f"{archive}.tar.gz", archive], cwd=served, check=True)
        digest = subprocess.run(["sha256sum", f"{archive}.tar.gz"], cwd=served, check=True,
                                capture_output=True, text=True).stdout
        if tamper:
            digest = "0" * 64 + digest[64:]
        (served / f"{archive}.tar.gz.sha256").write_text(digest)

        tools = root / "tools"
        tools.mkdir()
        calls = root / "calls"
        latest, listed = release_responses(stable, published)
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
*/releases/latest) {latest} ;;
*api.github.com*) {listed} ;;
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
        argv = ["/bin/sh", str(INSTALLER), *args]
        env = {**os.environ, "HOME": str(home), "PATH": f"{tools}:{os.environ['PATH']}"}
        if typed is None:
            result = subprocess.run(argv, cwd=root, env=env, text=True, capture_output=True,
                                    timeout=20, start_new_session=True)
        else:
            result = run_in_terminal(argv, root, env, typed)
        self.assertNotIn("TEST: clone reached", result.stdout)
        self.assertEqual((root / "LyraCore").exists(), checkout_exists)
        link = home / ".local/bin/lyracore"
        installed = home / ".local/share/lyracore/releases" / archive
        requested = calls.read_text().splitlines() if calls.exists() else []
        return result, link, installed, requested

    def test_the_default_installs_the_newest_release_and_links_it(self):
        result, link, installed, requested = self.install()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertTrue(link.is_symlink())
        self.assertEqual(link.resolve(), (installed / "bin/lyracore").resolve())
        self.assertIn("lyracore init my-realm", result.stdout)
        self.assertTrue(requested[0].endswith("/releases/latest"))
        self.assertTrue(requested[1].endswith("/releases?per_page=1"))
        self.assertIn(
            f"https://github.com/LyraCoreProject/LyraCore/releases/download/v{VERSION}/{ARCHIVE}.tar.gz",
            requested,
        )

    def test_version_picks_a_release_without_asking_github_for_the_newest(self):
        result, link, _, requested = self.install("--version", f"v{VERSION}", "--prerelease")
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
        self.assertIn("sh install.sh --source", result.stderr)
        self.assertEqual(requested, [])
        self.assertFalse(link.exists())

    def test_the_source_launcher_is_never_replaced(self):
        result, link, _, requested = self.install(existing_launcher="#!/bin/sh\n")
        self.assertEqual(result.returncode, 1)
        self.assertIn("install.sh --source", result.stderr)
        self.assertFalse(link.is_symlink())
        self.assertFalse(any(url.endswith(".tar.gz") for url in requested))

    def test_full_release_is_preferred_over_a_newer_prerelease(self):
        result, _, _, requested = self.install("--release", stable=True, archive_version=FULL_VERSION)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(sum("api.github.com" in url for url in requested), 1)
        self.assertTrue(requested[0].endswith("/releases/latest"))
        self.assertIn(f"/download/v{FULL_VERSION}/", requested[1])

    def test_prerelease_flag_opts_into_a_newer_prerelease(self):
        result, _, _, requested = self.install(
            "--release", "--prerelease", stable=True, archive_version=NEWER_PRERELEASE
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertTrue(requested[0].endswith("/releases?per_page=1"))
        self.assertIn(f"/download/v{NEWER_PRERELEASE}/", requested[1])

    def test_both_install_modes_refuse_an_empty_release_list(self):
        for mode in ("--source", "--release"):
            with self.subTest(mode=mode):
                result, link, _, requested = self.install(mode, published=False)
                self.assertEqual(result.returncode, 1)
                self.assertIn("No LyraCore Release has been published yet.", result.stderr)
                self.assertFalse(link.exists())
                self.assertEqual(len(requested), 2)

    def test_a_terminal_is_asked_which_install_and_enter_takes_the_release(self):
        result, link, _, _ = self.install(typed="\n")
        self.assertEqual(result.returncode, 0, result.stdout)
        self.assertIn("1  Official Release  Run a Realm.", result.stdout)
        self.assertIn("2  Source Checkout   Change LyraCore itself.", result.stdout)
        self.assertIn("Which one? [1]", result.stdout)
        self.assertTrue(link.is_symlink())

    def test_answer_two_sets_up_a_source_checkout(self):
        # An existing ./LyraCore is the first thing a Source Checkout refuses, before it looks at
        # this machine's toolchains.
        result, link, _, requested = self.install(typed="2\n", checkout_exists=True)
        self.assertEqual(result.returncode, 1)
        self.assertIn("LyraCore already exists", result.stdout)
        self.assertEqual(requested, [])
        self.assertFalse(link.exists())

    def test_another_answer_is_asked_again(self):
        result, link, _, _ = self.install(typed="maybe\n1\n")
        self.assertEqual(result.returncode, 0, result.stdout)
        self.assertIn("Type 1 or 2.", result.stdout)
        self.assertEqual(result.stdout.count("Which one? [1]"), 2)
        self.assertTrue(link.is_symlink())

    def test_a_machine_without_a_release_is_offered_the_source_first(self):
        result, link, _, requested = self.install(platform="Darwin", typed="1\n")
        self.assertIn("1  Official Release  Not available for Darwin x86_64 yet.", result.stdout)
        self.assertIn("Which one? [2]", result.stdout)
        self.assertEqual(result.returncode, 1)
        self.assertIn("no Official Release for Darwin", result.stdout)
        self.assertEqual(requested, [])
        self.assertFalse(link.exists())

    def test_a_flag_answers_the_question(self):
        # Nothing is typed: a question here would wait until the test times out.
        for flag in (("--release",), ("--version", VERSION)):
            with self.subTest(flag=flag):
                result, link, _, _ = self.install(*flag, typed="")
                self.assertEqual(result.returncode, 0, result.stdout)
                self.assertNotIn("Which one?", result.stdout)
                self.assertTrue(link.is_symlink())

    def test_without_a_terminal_the_release_is_installed_and_the_other_install_is_named(self):
        result, link, _, _ = self.install()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertNotIn("Which one?", result.stdout)
        self.assertIn("For a Source Checkout instead, add --source.", result.stdout)
        self.assertTrue(link.is_symlink())

    def test_both_installs_at_once_are_refused(self):
        result, link, _, requested = self.install("--release", "--source")
        self.assertEqual(result.returncode, 1)
        self.assertIn("two different installs", result.stderr)
        self.assertEqual(requested, [])
        self.assertFalse(link.exists())


if __name__ == "__main__":
    unittest.main()
