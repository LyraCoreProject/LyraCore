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
    latest = "echo https://github.com/LyraCoreProject/LyraCore/releases"
    if stable:
        latest += f"/tag/v{FULL_VERSION}"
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
https://github.com/LyraCoreProject/LyraCore/releases/latest) {latest} ;;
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
                checkout_exists=False, published=True, stable=False, archive_version=VERSION,
                kernel="6.1", libc="glibc 2.35", ldd="", missing=(), old_link=None,
                broken=False, limited=False, openssl="OpenSSL 3.0.0", redirect=None, broken_tar=False,
                other_release=None):
        root = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, root)
        if checkout_exists:
            (root / "LyraCore").mkdir()
        served = root / "served"
        archive = f"lyracore-{archive_version}-linux-x86_64"
        release = served / archive
        (release / "bin").mkdir(parents=True)
        launcher = release / "bin" / "lyracore"
        launcher.write_text("#!/bin/sh\n" + ("exit 42" if broken else 'test "$1" = --help') + "\n")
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
        if limited:
            listed = api_response({}, 403)
        if redirect is not None:
            latest = f"echo {shlex.quote(redirect)}"
        fakes = {
            "uname": f'case "$1" in -s) echo {platform};; -r) echo {kernel};; *) echo x86_64;; esac',
            "getconf": f"echo {shlex.quote(libc)}",
            "ldd": f"echo {shlex.quote(ldd)} >&2",
            "openssl": f"echo {shlex.quote(openssl)}",
            "ps": "exit 0",
            "python3": "exit 0",
            "shasum": 'exec "' + shutil.which("sha256sum") + '" "$3"',
            "curl": f"""
echo "$*" >> {shlex.quote(str(root / 'args'))}
out=''
for arg; do
case $prev in -o) out=$arg ;; esac
prev=$arg
done
url=$arg
echo "$url" >> {shlex.quote(str(calls))}
case $url in
https://github.com/LyraCoreProject/LyraCore/releases/latest) {latest} ;;
*api.github.com*) {listed} ;;
*) cp "{served}/${{url##*/}}" "$out" ;;
esac""",
            "git": 'echo "TEST: clone reached"; exit 1',
            "cargo": "exit 99",
            "spacetime": "exit 99",
        }
        commands = "tar gzip sha256sum cut head tail sed mkdir mktemp cp mv ln rm readlink grep"
        for name in commands.split():
            if name not in missing:
                (tools / name).symlink_to(shutil.which(name))
        if broken_tar:
            (tools / "tar").unlink()
            fakes["tar"] = "exit 1"
        for name, body in fakes.items():
            if name in missing:
                continue
            path = tools / name
            path.write_text("#!/bin/sh\n" + body + "\n")
            path.chmod(0o755)
        home = root / "home"
        if existing_launcher is not None:
            (home / ".local/bin").mkdir(parents=True)
            (home / ".local/bin/lyracore").write_text(existing_launcher)
        else:
            home.mkdir()
        if old_link:
            (home / ".local/bin").mkdir(parents=True)
            (home / ".local/bin/lyracore").symlink_to(home / old_link)
        if other_release:
            (home / ".local/share/lyracore/releases" / other_release).mkdir(parents=True)
        argv = ["/bin/sh", str(INSTALLER), *args]
        env = {**os.environ, "HOME": str(home), "PATH": str(tools), "LYRACORE_HOME": "", "LYRACORE_DOWNLOAD_URL": ""}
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

    def test_libc_refusal_leaves_home_empty(self):
        for libc, ldd, expected in (
            ("glibc 2.31", "", "glibc 2.31"), ("glibc 2.34", "", "glibc 2.34"),
            ("", "musl libc (x86_64)", "musl"), ("", "", "could not be identified"),
        ):
            with self.subTest(libc=libc, ldd=ldd):
                result, link, _, calls = self.install(libc=libc, ldd=ldd)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("glibc 2.35 or newer", result.stderr)
                self.assertIn(expected, result.stderr)
                self.assertEqual(calls, [])
                self.assertFalse(link.parents[1].exists())

    def test_windows_shells_and_wsl1_refuse_both_modes(self):
        for platform in ("Linux", "MINGW64_NT", "MSYS_NT", "CYGWIN_NT"):
            for mode in ("--source", "--release"):
                with self.subTest(platform=platform, mode=mode):
                    result, _, _, calls = self.install(mode, platform=platform, kernel="4.4-Microsoft")
                    self.assertNotEqual(result.returncode, 0)
                    self.assertIn("WSL2", result.stderr)
                    self.assertIn("docs/windows.md", result.stderr)
                    self.assertEqual(calls, [])

    def test_wsl2_and_ldd_fallback(self):
        result, _, _, _ = self.install(kernel="5.15-microsoft-standard-WSL2", libc="",
                                       ldd="ldd (GNU libc) 2.36")
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_install_tools_are_required_before_lookup(self):
        for missing in (("curl",), ("tar",), ("gzip",), ("sha256sum", "shasum")):
            with self.subTest(missing=missing):
                result, _, _, calls = self.install(missing=missing)
                self.assertIn("coreutils" if len(missing) == 2 else missing[0], result.stderr)
                self.assertNotEqual(result.returncode, 0)
                self.assertEqual(calls, [])

        result, _, _, calls = self.install(broken_tar=True)
        self.assertIn("tar with gzip support", result.stderr)
        self.assertEqual(calls, [])

    def test_source_leaves_dangling_links_alone(self):
        result, link, _, calls = self.install("--source", old_link="other")
        self.assertIn("leaving it alone", result.stderr)
        self.assertTrue(link.is_symlink())
        self.assertEqual(calls, [])

    def test_runtime_tools_are_optional_and_shasum_suffices(self):
        result, _, _, _ = self.install(missing=("openssl", "ps", "python3", "sha256sum"))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout.count("Note:"), 3)
        for package in ("openssl", "procps ", "procps-ng", "python3"):
            self.assertIn(package, result.stdout)
        result, _, _, _ = self.install(openssl="OpenSSL 1.1.1")
        self.assertEqual(result.returncode, 0)
        self.assertIn("OpenSSL 3", result.stdout)
        self.assertEqual(result.stdout.count("Note:"), 1)

    def test_only_release_links_are_replaced_after_validation(self):
        old = ".local/share/lyracore/releases/lyracore-old/bin/lyracore"
        for target in ("other", old.replace("old", "old/../../other")):
            result, link, _, calls = self.install(old_link=target)
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(link.readlink(), link.parents[2] / target)
            self.assertFalse(any(url.endswith(".tar.gz") for url in calls))
        result, link, installed, _ = self.install(old_link=old, broken=True)
        self.assertEqual(result.returncode, 42)
        self.assertNotIn("Installed", result.stdout)
        self.assertEqual(link.readlink(), link.parents[2] / old)
        self.assertFalse(installed.exists())
        self.assertFalse(list(installed.parents[1].glob(".download.*")))
        result, link, installed, _ = self.install(old_link=old)
        self.assertEqual(result.returncode, 0)
        self.assertEqual(link.readlink(), installed / "bin/lyracore")

    def test_lookup_errors(self):
        result, _, _, calls = self.install(redirect="https://example.org/tag/v1")
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(len(calls), 1)
        result, _, _, _ = self.install(limited=True)
        self.assertIn("HTTP 403", result.stderr)
        self.assertIn("limits anonymous requests", result.stderr)
        self.assertIn("sh install.sh --release --version VERSION", result.stderr)
        self.assertIn("https://github.com/LyraCoreProject/LyraCore/releases", result.stderr)
        self.assertNotIn(FULL_VERSION, result.stderr)

    def test_progress_only_for_archive_on_terminal(self):
        for typed, option in ((None, "--silent"), ("", "--progress-bar")):
            result, link, _, calls = self.install("--version", VERSION, typed=typed)
            self.assertEqual(result.returncode, 0)
            self.assertEqual(len(calls), 2)
            archive, checksum = (link.parents[3] / "args").read_text().splitlines()
            self.assertIn(option, archive)
            self.assertNotIn("--progress-bar", checksum)

    def test_the_default_installs_the_newest_release_and_links_it(self):
        result, link, installed, requested = self.install()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertTrue(link.is_symlink())
        self.assertEqual(link.resolve(), (installed / "bin/lyracore").resolve())
        self.assertIn("lyracore init my-realm", result.stdout)
        self.assertNotIn("lyracore update", result.stdout)
        self.assertTrue(requested[0].endswith("/releases/latest"))
        self.assertTrue(requested[1].endswith("/releases?per_page=1"))
        self.assertIn(
            f"https://github.com/LyraCoreProject/LyraCore/releases/download/v{VERSION}/{ARCHIVE}.tar.gz",
            requested,
        )

    def test_a_second_release_names_the_update_command(self):
        line = VERSION.rsplit("-")[0].rsplit(".", 1)[0]
        for made_by, can_move in ((f"{line}.0", True), (f"{line}.7", True), (f"{line}.7-rc.1", True),
                                  (f"{line}.0-alpha.0", False), ("9.9.0", False),
                                  ("custom-01234567", False)):
            with self.subTest(made_by=made_by):
                result, _, _, _ = self.install(other_release=f"lyracore-{made_by}-linux-x86_64")
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(f"To move it to {VERSION}" in result.stdout, can_move)
                self.assertEqual(result.stdout.count("lyracore update"), int(can_move))
                self.assertNotIn("docs/updating.md", result.stdout)

    def test_a_release_of_the_line_before_names_the_guide(self):
        for made_by, can_move in (("0.1.2", True), ("0.1.0-rc.1", False), ("0.3.0", False)):
            with self.subTest(made_by=made_by):
                result, _, _, _ = self.install("--version", "0.2.0", archive_version="0.2.0",
                                               other_release=f"lyracore-{made_by}-linux-x86_64")
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual("Before you move a Realm of LyraCore 0.1" in result.stdout, can_move)
                self.assertEqual("blob/v0.2.0/docs/updating.md" in result.stdout, can_move)
                self.assertEqual(result.stdout.count("lyracore update"), int(can_move))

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
        self.assertIn("lyracore build --version 0.2.0+myname", result.stderr)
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
        self.assertEqual(sum("api.github.com" in url for url in requested), 0)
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
