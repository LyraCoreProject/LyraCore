import hashlib
import io
import json
import os
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts/publish-release"
VERSION = "0.1.0-alpha.3"
TAG = f"v{VERSION}"
NAME = f"lyracore-{VERSION}-linux-x86_64"
COMMIT = "c41dd31d0000000000000000000000000000000a"

# Answers from the file `answers`, records every call, and fails the command named in `fails`.
FAKE = """#!{python}
import json, pathlib, shutil, sys
here = pathlib.Path({here!r})
call = [pathlib.Path(sys.argv[0]).name, *sys.argv[1:]]
with (here / "calls").open("a") as calls:
    calls.write(json.dumps(call) + "\\n")
if call[:3] == ["gh", "run", "download"]:
    shutil.copytree(here / "artifact", call[-1], dirs_exist_ok=True)
answers = json.loads((here / "answers").read_text())
if " ".join(call).startswith(answers["fails"]):
    sys.exit("no")
matching = [start for start in answers["output"] if " ".join(call).startswith(start)]
if matching:
    print(answers["output"][max(matching, key=len)])
"""


class PublishReleaseTests(unittest.TestCase):
    def setUp(self):
        self.here = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.here)
        # The script writes beside itself, so it runs in a checkout of its own.
        self.checkout = self.here / "checkout"
        (self.checkout / "scripts").mkdir(parents=True)
        shutil.copy(SCRIPT, self.checkout / "scripts")
        (self.checkout / "docs").mkdir()
        self.notes = self.checkout / "docs/release-notes-0.1.md"
        self.notes.write_text(f"# Notes\n\n## What is new in {VERSION}\n\nNews.\n")
        (self.here / "bin").mkdir()
        for tool in ("gh", "git"):
            path = self.here / "bin" / tool
            path.write_text(FAKE.format(python=sys.executable, here=str(self.here)))
            path.chmod(0o755)
        self.run_facts = dict(path=".github/workflows/release.yml", event="workflow_dispatch",
                              status="completed", conclusion="success", head_sha=COMMIT,
                              head_branch="release/0.1")
        self.git = {
            "git remote get-url": "git@github.com:LyraCoreProject/LyraCore.git",
            "git show": f"curl https://raw.githubusercontent.com/x/{TAG}/install.sh",
        }
        self.fails = "nothing"
        self.pack()

    def pack(self, version=VERSION, commit=COMMIT, mode=0o755):
        artifact = self.here / "artifact"
        artifact.mkdir(exist_ok=True)
        archive = artifact / f"{NAME}.tar.gz"
        manifest = json.dumps({"version": version, "core_commit": commit}).encode()
        with tarfile.open(archive, "w:gz") as tar:
            for path, content, bits in (("bin/lyracore", b"#!/bin/sh\n", mode),
                                        ("release.json", manifest, 0o644)):
                member = tarfile.TarInfo(f"{NAME}/{path}")
                member.size = len(content)
                member.mode = bits
                tar.addfile(member, io.BytesIO(content))
        digest = hashlib.sha256(archive.read_bytes()).hexdigest()
        self.checksum = artifact / f"{NAME}.tar.gz.sha256"
        self.checksum.write_text(f"{digest}  {archive.name}\n")

    def publish(self, *args, version=VERSION):
        run = "gh api repos/LyraCoreProject/LyraCore/actions/runs/7"
        artifacts = {"artifacts": [{"name": NAME, "expired": False}]}
        output = {run: json.dumps(self.run_facts), f"{run}/artifacts": json.dumps(artifacts), **self.git}
        (self.here / "answers").write_text(json.dumps({"fails": self.fails, "output": output}))
        env = {**os.environ, "PATH": f"{self.here / 'bin'}:{os.environ['PATH']}"}
        result = subprocess.run(
            [sys.executable, self.checkout / "scripts/publish-release", version, "7", *args],
            env=env, text=True, capture_output=True)
        calls = self.here / "calls"
        self.calls = [json.loads(line) for line in calls.read_text().splitlines()] if calls.exists() else []
        return result

    def written(self):
        """The calls that change something outside this machine, or the tags of the checkout."""
        return [call for call in self.calls
                if call[:2] == ["git", "push"] or call[:3] == ["gh", "release", "create"]
                or (call[:2] == ["git", "tag"] and "--list" not in call)]

    def assert_refused(self, reason, *args, **kwargs):
        result = self.publish("--yes", *args, **kwargs)
        self.assertEqual(result.returncode, 1, result.stdout)
        self.assertIn(reason, result.stderr)
        self.assertEqual(self.written(), [])

    def test_a_dry_run_prints_the_commands_and_changes_nothing(self):
        result = self.publish()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn(f"git tag {TAG} {COMMIT}", result.stdout)
        self.assertIn(f"gh release create {TAG}", result.stdout)
        self.assertNotIn("Warning", result.stdout)
        self.assertEqual(self.written(), [])

    def test_yes_runs_the_printed_commands_in_order(self):
        printed = re.findall(r"^  (.+)$", self.publish().stdout, re.MULTILINE)
        result = self.publish("--yes")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(re.findall(r"^  (.+)$", result.stdout, re.MULTILINE), printed)
        tag, push, release = self.written()
        self.assertEqual(tag, ["git", "tag", TAG, COMMIT])
        self.assertEqual(push, ["git", "push", "origin", f"refs/tags/{TAG}"])
        self.assertIn("--prerelease", release)

    def test_the_assets_are_the_files_that_the_installer_downloads(self):
        self.publish("--yes")
        assets = [Path(argument).name for argument in self.written()[-1][-2:]]
        served = self.here / "served"
        served.mkdir()
        fake = self.here / "bin/curl"
        fake.write_text(f'#!/bin/sh\nfor url; do :; done\necho "$url" >> "{served}/urls"\n'
                        f'while [ "$1" != -o ]; do shift; done\n'
                        f'cp "{self.here}/artifact/${{url##*/}}" "$2"\n')
        fake.chmod(0o755)
        home = self.here / "home"
        home.mkdir()
        (self.here / "bin/uname").write_text('#!/bin/sh\n[ "$1" = -s ] && echo Linux || echo x86_64\n')
        (self.here / "bin/uname").chmod(0o755)
        env = {**os.environ, "HOME": str(home), "PATH": f"{self.here / 'bin'}:{os.environ['PATH']}"}
        env.pop("LYRACORE_HOME", None)
        env.pop("LYRACORE_DOWNLOAD_URL", None)
        result = subprocess.run(["sh", ROOT / "install.sh", "--version", VERSION], env=env, text=True,
                                capture_output=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        base = f"https://github.com/LyraCoreProject/LyraCore/releases/download/{TAG}"
        self.assertEqual((served / "urls").read_text().split(), [f"{base}/{asset}" for asset in assets])

    def test_a_version_the_run_did_not_build_is_refused(self):
        self.notes.write_text("## What is new in 0.1.0-alpha.4\n")
        self.assert_refused(f"It has: {NAME}", version="0.1.0-alpha.4")
        self.assert_refused("is not a Release version", version="alpha")

    def test_a_version_without_release_notes_is_refused(self):
        self.assert_refused("docs/release-notes-0.2.md does not exist", version="0.2.0")
        self.notes.write_text("# Notes\n\n## What is new in 0.1.10\n")
        self.assert_refused("docs/release-notes-0.1.md has no section 'What is new in 0.1.1'", version="0.1.1")
        self.assertEqual(self.calls, [], "it asked GitHub first")
        self.assert_refused("has no artifact lyracore-0.1.10-", version="0.1.10")

    def test_a_run_that_did_not_succeed_is_refused(self):
        self.run_facts["conclusion"] = "failure"
        self.assert_refused("did not succeed: failure")
        self.run_facts.update(conclusion=None, status="in_progress")
        self.assert_refused("did not succeed: in_progress")

    def test_a_run_of_a_pull_request_or_of_another_workflow_is_refused(self):
        self.run_facts["event"] = "pull_request"
        self.assert_refused("started by pull_request")
        self.run_facts.update(event="push", path=".github/workflows/rust.yml")
        self.assert_refused("is not a run of")

    def test_a_tag_that_exists_is_refused(self):
        self.git["git tag --list"] = TAG
        self.assert_refused("already exists in this checkout")
        self.git["git tag --list"] = ""
        self.git["git ls-remote"] = f"{COMMIT}\trefs/tags/{TAG}"
        self.assert_refused("already exists on GitHub")

    def test_another_origin_is_refused(self):
        self.git["git remote get-url"] = "https://github.com/someone/LyraCore.git"
        self.assert_refused("origin is")

    def test_an_archive_that_is_not_what_it_says_is_refused(self):
        self.pack(version="0.1.0-alpha.2")
        self.assert_refused("release.json says version")
        self.pack(commit="0" * 40)
        self.assert_refused("release.json says core_commit")
        self.pack(mode=0o644)
        self.assert_refused("is not executable")
        self.pack()
        self.checksum.write_text(f"{'0' * 64}  {NAME}.tar.gz\n")
        self.assert_refused("SHA-256")
        self.checksum.unlink()
        self.assert_refused("holds no")

    def test_a_readme_that_names_another_tag_is_reported(self):
        self.git["git show"] = "curl https://raw.githubusercontent.com/x/v0.1.0-alpha.30/install.sh"
        self.assertIn("Warning: README.md", self.publish().stdout)

    def test_a_failed_release_after_the_tag_prints_what_is_left(self):
        self.fails = "gh release create"
        result = self.publish("--yes")
        self.assertEqual(result.returncode, 1)
        self.assertIn("run the rest by hand", result.stderr)
        self.assertIn("gh release create", result.stderr)
        self.assertNotIn("git push", result.stderr)

    def test_the_notes_become_text_for_a_release_page(self):
        self.notes.write_text(
            f"# Notes\n\nIntroduction.\n\n## What is new in {VERSION}\n\n"
            "One line after 27 December\n2026. [Restart](./native-operations.md#what) ends.\n\n"
            "- Item\n  goes on.\n- [Next](../SECURITY.md)\n\n  ```bash\n  one\n  two\n  ```\n\n| a |\n| b |\n\n"
            "[All changes](#all-changes)\n\n"
            "## What is new in 0.1.0-alpha.2\n\nOld.\n\n### Speed\n\n## All changes\n")
        self.assertEqual(self.publish().returncode, 0)
        page = self.checkout / f"target/publish-release/{TAG}/release-notes.md"
        base = f"https://github.com/LyraCoreProject/LyraCore/blob/{TAG}"
        self.assertEqual(
            page.read_text(),
            f"## What is new\n\nOne line after 27 December 2026. [Restart]({base}/docs/native-operations.md#what) ends.\n\n"
            f"- Item goes on.\n- [Next]({base}/SECURITY.md)\n\n  ```bash\n  one\n  two\n  ```\n\n| a |\n| b |\n\n"
            f"[All changes]({base}/docs/release-notes-0.1.md#all-changes)\n\n"
            f"To start a new Realm, follow [Run the Official Release]({base}/docs/quickstart-release.md). "
            f"The [release notes]({base}/docs/release-notes-0.1.md) say what works and what does not.\n")


class InstallCommandTests(unittest.TestCase):
    def test_two_pages_hold_the_same_version_of_the_install_script(self):
        holders = []
        for path in [*ROOT.glob("*.md"), *ROOT.glob("docs/**/*.md"), ROOT / "install.sh"]:
            urls = re.findall(r"raw\.githubusercontent\.com/LyraCoreProject/LyraCore/(\S+)/install\.sh",
                              path.read_text(encoding="utf-8"))
            holders += [(path.name, ref) for ref in urls]
        self.assertEqual([name for name, _ in holders], ["README.md", "quickstart-release.md"])
        self.assertEqual(holders[0][1], holders[1][1])
        self.assertRegex(holders[0][1], r"^v\d+\.\d+\.\d+")


if __name__ == "__main__":
    unittest.main()
