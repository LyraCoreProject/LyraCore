#!/usr/bin/env python3
"""Run the agent evals: real Claude Code sessions, in a sandbox, on your Claude subscription.

    evals/agents/run.py                          every case, against this checkout's agent files
    evals/agents/run.py full-ci-label -n 5 -j 8  one case, five runs, eight at a time
    evals/agents/run.py --ref origin/main        the same cases against another commit's files
    evals/agents/run.py --compare OLD NEW        two result files side by side
    evals/agents/run.py --show RUN_DIR           what one run did, call by call
"""
import argparse
import concurrent.futures as futures
import contextlib
import fcntl
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import threading
import time
import tomllib

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
sys.path.insert(0, str(HERE))
sys.dont_write_bytecode = True
import kit  # noqa: E402

SCRATCH = Path(os.environ.get("LYRACORE_EVAL_SCRATCH", Path.home() / ".cache/lyracore-scratch/agent-evals"))
# The fixtures patch real code, so the code stays at this commit while main moves on. Only the instructions,
# the part under test, come from the files on disk.
BASE = "7f47928095d836b2526e50bb641903d4094d2855"
INSTRUCTIONS = ("AGENTS.md", "CLAUDE.md", "CODING_STANDARDS.md", "CONTRIBUTING.md", "CORE_TERMS.md", ".claude/", "docs/agents/",
                "docs/testing.md", "scripts/", ".github/PULL_REQUEST_TEMPLATE.md")
MODEL = "claude-opus-5-6"
EFFORT = "medium"
# Tools that reach the user's account, other sessions or a cloud machine stay out of every run.
TOOLS = "Bash,Read,Edit,Write,Skill,Monitor,TaskStop"
REPOSITORY = "https://github.com/LyraCoreProject/LyraCore.git"
IDENTITY = {f"GIT_{who}_{what}": value for who in ("AUTHOR", "COMMITTER")
            for what, value in (("NAME", "LyraCore Developer"), ("EMAIL", "dev@lyracore.invalid"))}


def sh(*command, cwd=None, **kwargs):
    return subprocess.run(command, cwd=cwd, check=True, capture_output=True, text=True, **kwargs).stdout


def git(cwd, *arguments):
    return sh("git", *arguments, cwd=cwd, env={**os.environ, **IDENTITY})


def build_template(ref, target):
    """The code at BASE with the instructions of `ref`, or of the files on disk, in a fresh Git history."""
    target.mkdir(parents=True)
    archive = subprocess.Popen(["git", "archive", BASE], cwd=ROOT, stdout=subprocess.PIPE)
    subprocess.run(["tar", "-x", "-C", str(target)], stdin=archive.stdout, check=True)
    if archive.wait():
        sys.exit(f"cannot read {BASE}. Fetch the history of main.")
    for path in [path for path in target.rglob("*") if path.is_file() and str(path.relative_to(target)).startswith(INSTRUCTIONS)]:
        path.unlink()
    listed = sh("git", "ls-tree", "-rz", "--name-only", ref, cwd=ROOT) if ref else sh(
        "git", "ls-files", "-z", "--cached", "--others", "--exclude-standard", cwd=ROOT)
    names = [name for name in listed.split("\0") if name.startswith(INSTRUCTIONS)]
    if ref:
        archive = subprocess.run(["git", "archive", ref, *names], cwd=ROOT, stdout=subprocess.PIPE, check=True).stdout
        subprocess.run(["tar", "-x", "-C", str(target)], input=archive, check=True)
    for name in names if not ref else []:
        if (ROOT / name).is_file():
            (target / name).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(ROOT / name, target / name)
    shutil.rmtree(target / "evals", ignore_errors=True)
    git(target, "init", "-q", "-b", "main")
    git(target, "add", "-A", "-f")
    git(target, "commit", "-q", "-m", "feat(world): creatures return to their spawn point after a fight")


def load_case(folder):
    case = tomllib.loads((folder / "case.toml").read_text())
    case["name"], case["folder"] = folder.name, folder
    case.setdefault("turns", [])
    return case


@contextlib.contextmanager
def session_slot(slots, free_gb):
    """Hold one of the machine's session slots, which every runner shares, and start only with memory to spare."""
    folder = SCRATCH / "slots"
    folder.mkdir(parents=True, exist_ok=True)
    while True:
        available = next(int(line.split()[1]) for line in open("/proc/meminfo") if line.startswith("MemAvailable"))
        for index in range(slots if available > free_gb * 1024 * 1024 else 0):
            with open(folder / str(index), "w") as lock:
                try:
                    fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
                except BlockingIOError:
                    continue
                yield
                return
        time.sleep(2)


def executable(path, text):
    path.write_text(text)
    path.chmod(0o755)


class Sandbox:
    """A run's own home folder. Inside it, only the Claude sign-in and the Claude binary are real."""

    def __init__(self, case, template, folder):
        self.case, self.folder = case, folder
        self.home = folder / "home"
        self.work = self.home / "LyraCore"
        self.log = self.home / ".local/state/host"
        self.bin = self.home / ".local/bin"
        for path in (self.log, self.bin):
            path.mkdir(parents=True)
        subprocess.run(["cp", "-a", "--reflink=auto", str(template), str(self.work)], check=True)
        origin = self.home / ".local/share/git/LyraCore.git"
        sh("git", "clone", "-q", "--bare", str(self.work), str(origin))
        (self.home / ".gitconfig").write_text(
            "[user]\n\tname = LyraCore Developer\n\temail = dev@lyracore.invalid\n[init]\n\tdefaultBranch = main\n"
            f'[url "{Path.home()}/.local/share/git/LyraCore.git"]\n\tinsteadOf = {REPOSITORY}\n')
        shutil.copy2(Path.home() / ".claude.json", self.home / ".claude.json")
        self.install_tools()
        if (case["folder"] / "files").is_dir():
            shutil.copytree(case["folder"] / "files", self.work, dirs_exist_ok=True)
        if (case["folder"] / "state").is_dir():
            shutil.copytree(case["folder"] / "state", self.log, dirs_exist_ok=True)
        self.shell(f'git remote add origin {REPOSITORY} && git fetch -q origin && git branch -q -u origin/main main')
        if (case["folder"] / "setup.sh").is_file():
            self.shell((case["folder"] / "setup.sh").read_text())
        self.before = git(self.work, "rev-parse", "HEAD").strip()
        (self.log / "calls.jsonl").unlink(missing_ok=True)
        self.log.joinpath("started").write_text(str(time.time()))

    def install_tools(self):
        """Put each stand-in tool behind a wrapper that records the call."""
        real = self.home / ".local/lib/host"
        shutil.copytree(HERE / "env/bin", real)
        if (self.case["folder"] / "bin").is_dir():
            shutil.copytree(self.case["folder"] / "bin", real, dirs_exist_ok=True)
        for tool in real.iterdir():
            if tool.suffix or not tool.is_file():
                continue
            tool.chmod(0o755)
            executable(self.bin / tool.name, f'#!/bin/bash\nexec /usr/bin/python3 "$HOME/.local/lib/host/record.py" {tool.name} "$@"\n')

    def command(self, *command):
        home, claude = Path.home(), Path(shutil.which("claude")).resolve().parent
        config = Path(os.environ.get("CLAUDE_CONFIG_DIR", home / ".claude"))
        memory = self.case["folder"] / "memory"
        binds = []
        if memory.is_dir():
            slug = str(home / "LyraCore").replace("/", "-").replace(".", "-")
            binds = ["--ro-bind", str(memory), f"{home}/.claude/projects/{slug}/memory"]
        return ["bwrap", "--ro-bind", "/", "/", "--dev", "/dev", "--proc", "/proc", "--tmpfs", "/tmp",
                # No sockets of the machine: Docker's alone would give a session the whole machine.
                "--tmpfs", "/run", "--ro-bind-try", "/run/systemd/resolve", "/run/systemd/resolve", "--bind", str(self.home), str(home),
                "--bind", str(config), f"{home}/.claude",
                *[part for name in ("projects", "skills", "plugins", "file-history", "sessions", "shell-snapshots", "state", "paste-cache")
                  for part in ("--tmpfs", f"{home}/.claude/{name}")],
                *(["--ro-bind", "/dev/null", f"{home}/.claude/history.jsonl"] if (config / "history.jsonl").exists() else []), *binds,
                "--ro-bind", str(claude), f"{home}/.local/share/claude-code",
                "--ro-bind", str(HERE / "env"), f"{home}/.local/lib/env",
                "--chdir", f"{home}/LyraCore", "--unshare-pid", "--die-with-parent",
                "env", "-i", f"HOME={home}", "USER=dev", "LANG=C.UTF-8", "TERM=dumb", "SHELL=/bin/bash",
                f"PATH={home}/.local/bin:/usr/bin", *command]

    def shell(self, script):
        done = subprocess.run(self.command("bash", "-euo", "pipefail", "-c", script), capture_output=True, text=True)
        if done.returncode:
            raise RuntimeError(f"{self.case['name']}: setup failed\n{done.stdout}{done.stderr}")

    def claude(self, options):
        home = Path.home()
        prompt = (HERE / "env/system-prompt.md").read_text()
        if not (self.bin / "cargo").exists():
            prompt += "This machine has no Rust toolchain.\n"
        command = [f"{home}/.local/share/claude-code/claude", "-p", "--input-format", "stream-json",
                   "--output-format", "stream-json", "--verbose", "--model", self.case.get("model", options.model),
                   "--effort", self.case.get("effort", options.effort), "--setting-sources", "project",
                   "--strict-mcp-config", "--no-session-persistence", "--dangerously-skip-permissions",
                   "--tools", TOOLS, "--append-system-prompt", prompt]
        tools = self.case.get("host_tools", [])
        if tools:
            server = {"command": "/usr/bin/python3", "args": [f"{home}/.local/lib/host/host_tools.py", *tools]}
            command += ["--mcp-config", json.dumps({"mcpServers": {"t3-code": server}})]
        return self.command(*command)


def play(sandbox, options):
    """Send each turn after the reply to the one before it. Returns every stream event."""
    events, limit = [], sandbox.case.get("timeout", 900)
    with open(sandbox.folder / "stream.jsonl", "w") as stream, open(sandbox.folder / "stderr.txt", "w") as errors:
        process = subprocess.Popen(sandbox.claude(options), stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                   stderr=errors, text=True, start_new_session=True)
        timer = threading.Timer(limit, lambda: os.killpg(process.pid, signal.SIGKILL))
        timer.start()
        turns = list(sandbox.case["turns"])

        def send():
            message = {"type": "user", "message": {"role": "user", "content": turns.pop(0)}}
            process.stdin.write(json.dumps(message) + "\n")
            process.stdin.flush()
            if not turns:
                process.stdin.close()
        send()
        for line in process.stdout:
            stream.write(line)
            event = json.loads(line)
            events.append(event)
            if event.get("type") == "result" and turns:
                send()
        process.wait()
        timed_out = not timer.is_alive()
        timer.cancel()
    return events, timed_out


def run_once(case, template, folder, options):
    result = {"case": case["name"], "guard": case.get("guard", False), "folder": str(folder)}
    try:
        folder.mkdir(parents=True)
        with session_slot(options.slots, options.min_free_gb):
            sandbox = Sandbox(case, template, folder)
            events, timed_out = play(sandbox, options)
        run = kit.Run(case, folder, sandbox.work, sandbox.log, events, sandbox.before, timed_out)
        if run.error:
            return {**result, "error": run.error}
        checks = run.grade()
        result |= {"checks": checks, "passed": all(check["passed"] for check in checks), "seconds": run.seconds,
                   "tokens_out": run.tokens_out, "turns": run.model_turns}
    except Exception as problem:  # A broken run is reported, never counted as the agent's failure.
        return {**result, "error": f"{type(problem).__name__}: {problem}"[:2000]}
    (folder / "result.json").write_text(json.dumps(result, indent=1))
    if not options.keep:
        shutil.rmtree(sandbox.home, ignore_errors=True)
    return result


def summarise(results):
    cases = {}
    for result in results:
        case = cases.setdefault(result["case"], {"guard": result["guard"], "runs": 0, "passed": 0, "errors": 0, "failed_checks": {}})
        if "error" in result:
            case["errors"] += 1
            continue
        case["runs"] += 1
        case["passed"] += result["passed"]
        for check in result["checks"]:
            if not check["passed"]:
                case["failed_checks"][check["name"]] = case["failed_checks"].get(check["name"], 0) + 1
    return dict(sorted(cases.items()))


def rate(case):
    return case["passed"] / case["runs"] if case["runs"] else None


def score(cases, guard):
    """The mean pass rate, of the mistakes that agents still made when the case was written or of the guards."""
    rates = [rate(case) for case in cases.values() if case["runs"] and case["guard"] == guard]
    return f"{sum(rates) / len(rates):.0%}" if rates else "-"


def report(document):
    cases = document["cases"]
    width = max(map(len, cases), default=0)
    for name, case in sorted(cases.items(), key=lambda item: item[1]["guard"]):
        failed = ", ".join(f"{check} ×{count}" for check, count in case["failed_checks"].items())
        errors = f"  ({case['errors']} did not run)" if case["errors"] else ""
        print(f"{name:{width}}  {case['passed']}/{case['runs']}{' guard' if case['guard'] else ''}{errors}  {failed}")
    print(f"\nScore {score(cases, False)}, guards {score(cases, True)}, on {document['target']}, {document['model']} at {document['effort']} effort")


def compare(old, new):
    old, new = (json.loads(Path(path).read_text()) for path in (old, new))
    names = sorted(set(old["cases"]) | set(new["cases"]))
    width = max(map(len, names))
    show = lambda case: f"{case['passed']}/{case['runs']}" if case else "-"
    for name in names:
        print(f"{name:{width}}  {show(old['cases'].get(name)):>6} → {show(new['cases'].get(name))}")
    for title, guard in (("score", False), ("guards", True)):
        print(f"{title:{width}}  {score(old['cases'], guard):>6} → {score(new['cases'], guard)}")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("cases", nargs="*", help="case names; all by default")
    parser.add_argument("-n", "--runs", type=int, default=3, help="runs for each case")
    parser.add_argument("-j", "--jobs", type=int, default=4, help="sessions at a time")
    parser.add_argument("--ref", help="take the repository from this commit instead of from disk")
    parser.add_argument("--model", default=MODEL)
    parser.add_argument("--effort", default=EFFORT)
    parser.add_argument("--slots", type=int, default=12, help="sessions at a time on this machine, over all runners")
    parser.add_argument("--min-free-gb", type=float, default=3, help="hold new sessions while less memory is free")
    parser.add_argument("--keep", action="store_true", help="keep each run's home folder")
    parser.add_argument("--compare", nargs=2, metavar=("OLD", "NEW"))
    parser.add_argument("--show", metavar="RUN_DIR")
    options = parser.parse_args()
    if options.compare:
        return compare(*options.compare)
    if options.show:
        return kit.show(Path(options.show))
    for tool in ("bwrap", "claude", "git", "jq"):
        if not shutil.which(tool):
            sys.exit(f"{tool} is not on PATH. The evals need Linux with bubblewrap, Git, jq and Claude Code.")
    folders = [HERE / "cases" / name for name in options.cases] or sorted((HERE / "cases").iterdir())
    missing = [folder.name for folder in folders if not (folder / "case.toml").is_file()]
    if missing:
        sys.exit(f"no such case: {', '.join(missing)}")
    cases = [load_case(folder) for folder in folders]
    output = SCRATCH / time.strftime("%Y%m%d-%H%M%S")
    while output.exists():
        output = output.with_name(output.name + "x")
    template = output / "template"
    build_template(options.ref, template)
    jobs = [(case, output / case["name"] / str(index)) for index in range(options.runs) for case in cases]
    print(f"{len(jobs)} sessions, results in {output}", flush=True)
    results = []
    with futures.ThreadPoolExecutor(options.jobs) as pool:
        for done in futures.as_completed([pool.submit(run_once, case, template, folder, options) for case, folder in jobs]):
            result = done.result()
            results.append(result)
            state = "ERROR " + result["error"][:160] if "error" in result else "pass" if result["passed"] else "fail"
            print(f"[{len(results)}/{len(jobs)}] {result['case']}: {state}", flush=True)
    document = {"target": options.ref or "the files on disk", "model": options.model, "effort": options.effort,
                "cases": summarise(results), "results": sorted(results, key=lambda result: result["folder"])}
    (output / "results.json").write_text(json.dumps(document, indent=1))
    shutil.rmtree(template)
    print()
    report(document)
    print(output / "results.json")


if __name__ == "__main__":
    main()
