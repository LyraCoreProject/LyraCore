"""Check the Source Checkout's editor command inside a fresh Linux desktop session."""

import os
from pathlib import Path
import signal
import subprocess
import time


def wait_for_frontend(cli, logs):
    # The first launch fetches and builds Meld before starting the desktop.
    deadline = time.monotonic() + 15 * 60
    while time.monotonic() < deadline:
        if cli.poll() is not None:
            raise RuntimeError(f"lyracore editor exited early with status {cli.returncode}")
        if any(b"Welcome! RMB orbit" in log.read_bytes() for log in logs.glob("*.log")):
            return
        time.sleep(1)
    raise RuntimeError("Meld did not log its frontend welcome message")


def meld_process(cli):
    revision = Path(".lyracore-editor-rev").read_text().strip()
    binary = Path(".lyracore/editor", revision, "build/bin/Meld").resolve()
    children = Path(f"/proc/{cli.pid}/task/{cli.pid}/children").read_text().split()
    for pid in children:
        process = Path("/proc", pid)
        if (process / "exe").resolve() == binary:
            return process
    raise RuntimeError("The CLI has no running child from the pinned Meld installation")


def check_desktop(process, client):
    expected = {
        "MELD_LYRACORE_URL": "http://127.0.0.1:3000",
        "MELD_LYRACORE_DATABASE": "lyracore",
        "MELD_LYRACORE_TOKEN_FILE": Path(".lyracore/native-owner-token").resolve(strict=True),
        "MELD_WOW_PATH": client.resolve(strict=True),
    }
    environment = (process / "environ").read_bytes().split(b"\0")
    for name, value in expected.items():
        if f"{name}={value}".encode() not in environment:
            raise RuntimeError(f"Meld did not receive the expected {name}")

    # The welcome page reads session settings without querying the Realm.
    subprocess.run(["./lyracore", "sql", "SELECT id FROM game_account"], timeout=15, check=True)


def stop(cli, desktop):
    # Ctrl+C goes to both the launcher and the desktop.
    try:
        os.killpg(cli.pid, signal.SIGINT)
        for _ in range(100):
            if cli.poll() is not None and (desktop is None or not (desktop / "exe").exists()):
                return
            time.sleep(0.1)
        os.killpg(cli.pid, signal.SIGKILL)
        raise RuntimeError("The editor did not stop on Ctrl+C")
    except ProcessLookupError:
        cli.wait(timeout=5)


def main():
    scratch = Path(os.environ["RUNNER_TEMP"])
    output = scratch / "meld-desktop"
    output.mkdir()
    cli = subprocess.Popen(
        ["./lyracore", "editor"], start_new_session=True,
        env={**os.environ, "XDG_CACHE_HOME": str(output)},
    )
    desktop = None
    try:
        try:
            wait_for_frontend(cli, output / "Meld/logs")
            desktop = meld_process(cli)
            check_desktop(desktop, scratch / "client")
            time.sleep(6)  # Match Meld's smoke-linux.sh delay before capturing the window.
        finally:
            subprocess.run(
                ["import", "-window", "root", output / "desktop.png"], timeout=10, check=True
            )
        if cli.poll() is not None or meld_process(cli) != desktop:
            raise RuntimeError("Meld exited after mounting its frontend")
        print("Meld mounted its frontend with the checkout's client and running Realm")
    finally:
        stop(cli, desktop)


if __name__ == "__main__":
    main()
