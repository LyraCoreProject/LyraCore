"""Check the editor command in a Source Checkout or a Release Project Folder."""

import argparse
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import time


def wait_for_frontend(cli, logs, timeout):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if cli.poll() is not None:
            raise RuntimeError(f"lyracore editor exited early with status {cli.returncode}")
        if any(b"Welcome! RMB orbit" in log.read_bytes() for log in logs.glob("*.log")):
            return
        time.sleep(1)
    raise RuntimeError("Meld did not log its frontend welcome message")


def meld_process(cli, binary):
    children = Path(f"/proc/{cli.pid}/task/{cli.pid}/children").read_text().split()
    for pid in children:
        process = Path("/proc", pid)
        if (process / "exe").resolve() == binary:
            return process
    raise RuntimeError(f"The CLI has no running child from {binary}")


def check_desktop(process, command, project, settings):
    expected = {
        "MELD_LYRACORE_PROJECT": project,
        "MELD_LYRACORE_URL": "http://127.0.0.1:3000",
        "MELD_LYRACORE_DATABASE": "lyracore",
        "MELD_LYRACORE_TOKEN_FILE": Path(".lyracore/native-owner-token").resolve(strict=True),
        **settings,
    }
    environment = (process / "environ").read_bytes().split(b"\0")
    for name, value in expected.items():
        if f"{name}={value}".encode() not in environment:
            raise RuntimeError(f"Meld did not receive the expected {name}")

    saved = json.loads((project / "meld-project.json").read_text())
    if saved != {"name": "LyraCore Realm", "clientPath": str(settings.get("MELD_WOW_PATH", ""))}:
        raise RuntimeError(f"Meld wrote an unexpected Realm project: {saved}")

    # The welcome page reads session settings without querying the Realm.
    subprocess.run([command, "sql", "SELECT id FROM game_account"], timeout=15, check=True)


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
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--release", type=Path, help="Root of the unpacked Official Release")
    release = parser.parse_args().release
    scratch = Path(os.environ["RUNNER_TEMP"])
    if release:
        command = "lyracore"
        binary = (release / "libexec/meld").resolve(strict=True)
        compiler = (release / "libexec/lyracore-importer").resolve(strict=True)
        project = Path("editor").resolve()
        settings = {"MELD_LYRACORE_SPELL_COMPILER": compiler}
        timeout = 60
    else:
        command = "./lyracore"
        revision = Path(".lyracore-editor-rev").read_text().strip()
        binary = Path(".lyracore/editor", revision, "build/bin/Meld").resolve()
        project = Path(".lyracore/editor-project").resolve()
        settings = {"MELD_WOW_PATH": (scratch / "client").resolve(strict=True)}
        timeout = 15 * 60  # The first launch fetches and builds Meld.

    output = scratch / "meld-desktop"
    output.mkdir()
    cli = subprocess.Popen(
        [command, "editor"], start_new_session=True,
        env={**os.environ, "XDG_CACHE_HOME": str(output)},
    )
    desktop = None
    try:
        try:
            wait_for_frontend(cli, output / "Meld/logs", timeout)
            desktop = meld_process(cli, binary)
            check_desktop(desktop, command, project, settings)
            time.sleep(6)  # Match Meld's smoke-linux.sh delay before capturing the window.
        finally:
            if release:
                # Xvfb's framebuffer gives us a picture without installing ImageMagick.
                shutil.copyfile(scratch / "Xvfb_screen0", output / "desktop.xwd")
            else:
                subprocess.run(
                    ["import", "-window", "root", output / "desktop.png"], timeout=10, check=True
                )
        if cli.poll() is not None or meld_process(cli, binary) != desktop:
            raise RuntimeError("Meld exited after mounting its frontend")
        print("Meld mounted its frontend with the project's running Realm")
    finally:
        stop(cli, desktop)


if __name__ == "__main__":
    main()
