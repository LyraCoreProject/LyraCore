# LyraCore on Windows

> We have not tested the Windows route ourselves yet. If a step fails, please
> [report it](#reporting-problems).

LyraCore does not run on native Windows. Run the Realm in WSL2 with Ubuntu, and keep the game
client on Windows.

This page covers what differs on WSL2. For everything else, follow the
[quickstart](quickstart-source.md) inside Ubuntu.

## Running the Official Release

To run a server without installing the toolchains:

1. [Install WSL2 and Ubuntu](#1-install-wsl2-and-ubuntu) (step 1 below).
2. Follow [Run the Official Release](quickstart-release.md) inside Ubuntu.
3. For the import, give the path of your Windows client. Ubuntu sees the Windows drives under
   `/mnt`, so `C:\` is `/mnt/c`, and `wslpath` converts a path for you:

   ```bash
   lyracore import --client-data "$(wslpath 'C:\Games\World of Warcraft\Data')"
   ```

4. [Connect the client](#3-connect-the-client-on-windows) as step 3 below shows.

The Release requires an x86_64 processor. It needs no checkout and no compiler, only these packages:

```bash
sudo apt-get update
sudo apt-get install -y curl openssl procps python3
```

Ubuntu asks for the password of the Linux user you made. It shows nothing while you type.

Keep the project folder in your Linux home directory.

### While the Realm runs

**Keep an Ubuntu window open.** Windows can stop Ubuntu, and the Realm with it, after the last
Ubuntu window closes, even if you set up the systemd service. Run `lyracore stop` before you close
the last window or shut down Windows.

**Check the memory limit.** By default, WSL2 gets half of the PC's memory, and 8 GiB is enough for
the full import. On a PC with less than 16 GB, do one of these before you import:

- Set `memory=8GB` under `[wsl2]` in `%UserProfile%\.wslconfig`, then run `wsl --shutdown` in
  **PowerShell** and start Ubuntu again.
- Import the smaller world: add `--world-profile alliance-single` to the import command.

## Reporting problems

If a step fails, open an issue with the exact error and the diagnostic output for your setup:

| Setup | Output to include |
| --- | --- |
| Checkout | `./lyracore doctor` |
| Release | `lyracore status` and `lyracore logs` |

## 1. Install WSL2 and Ubuntu

1. Open **PowerShell** as Administrator and run:

   ```powershell
   wsl --install -d Ubuntu-24.04
   wsl --list --verbose
   ```

2. Restart Windows if it asks.
3. Open **Ubuntu** from the Start menu and create your Linux user.
4. Check that the `VERSION` column of `wsl --list --verbose` says `2`. The LyraCore installer
   refuses WSL1. If it says `1`, run:

   ```powershell
   wsl --set-version Ubuntu-24.04 2
   ```

## 2. Keep the checkout in the Linux file system

Do not clone under `/mnt/c/...`, and do not clone with Git for Windows. Builds on the Windows drive
are much slower, and Linux file permissions do not work there. Microsoft
[recommends the Linux file system](https://learn.microsoft.com/en-us/windows/wsl/filesystems) for
this kind of project.

1. In **Ubuntu**, install the [Ubuntu requirements](requirements.md#ubuntu-2404).
2. Run the installer from your Linux home directory, so that the checkout is `~/LyraCore`.
3. Start the Realm and create an Account as the quickstart shows, from
   [step 3](quickstart-source.md#3-start-the-realm).

## 3. Connect the client on Windows

1. In the Windows client folder, edit `realmlist.wtf` to say:

   ```
   set realmlist 127.0.0.1
   ```

2. Start `WoW.exe`.

WSL forwards `127.0.0.1` from Windows to the Realm in Ubuntu. See
[WSL networking](https://learn.microsoft.com/en-us/windows/wsl/networking).

## 4. Import from the Windows client

The client data can stay on Windows. Only the checkout or project folder must be in the Linux file
system.

Ubuntu sees the Windows drives under `/mnt`. Use `wslpath` to convert the path of the client's
`Data` folder, and keep the quotes, because the path can contain spaces:

```bash
lyracore config set client-data "$(wslpath 'C:\Games\World of Warcraft\Data')"
lyracore import
```

## Troubleshooting

The [troubleshooting page](troubleshooting.md) covers failures not listed here. They are the same on
WSL.

### `./lyracore` fails with Windows line endings

The checkout has Windows line endings if `./lyracore` prints either of these:

- `cannot execute: required file not found`
- `/bin/sh^M: bad interpreter: No such file or directory`

With `sh ./lyracore`, the same checkout prints either of these:

- `set: Illegal option -`
- `.lyracore-cli-rev must hold one 40-character lowercase hex commit SHA`

**Cause:** A Windows program changed the files, or the clone is older than 25 October 2026.

**Fix:** Make a new clone inside Ubuntu, in `~`.

### The build is very slow, or fails with permission errors

Run `pwd` in Ubuntu. If the path starts with `/mnt/`, the checkout is on the Windows drive. Make a
new clone in `~`.

### The client says "Unable to connect"

1. Check the Realm in **Ubuntu**:
   - With a checkout, run `lyracore dev status`.
   - With a Release, run `lyracore status` in the project folder.
2. If the Realm is healthy, check that `realmlist.wtf` says `127.0.0.1` and that no other Windows
   program uses port 3724 or 8085.

A VPN or a custom `.wslconfig` can stop the forwarding of `127.0.0.1`. On Windows 11 22H2 or later:

1. Set `networkingMode=mirrored` under `[wsl2]` in `%UserProfile%\.wslconfig`.
2. Run `wsl --shutdown` in **PowerShell**.
3. Start Ubuntu again.
