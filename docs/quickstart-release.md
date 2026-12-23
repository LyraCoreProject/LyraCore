# Run the Official Release

A Realm from the Official Release, the world imported, and a 1.12.1 client logged in to it. You
install no compiler and no database. To change core systems instead, see
[Build from source](./quickstart-source.md).

- **Linux x86_64 with glibc 2.35 or later**, such as Ubuntu 22.04, Debian 12 or Fedora 36 and later.
  Other Linux (glibc) and macOS machines, x86_64 or arm64, can build their own Release from a Source
  Checkout. On Windows, install WSL2 and Ubuntu with
  [step 1 of the Windows guide](./windows.md#1-install-wsl2-and-ubuntu), then follow this page inside
  Ubuntu.
- **OpenSSL 3 or newer** on your PATH, for the keys that `lyracore start` creates.
- **`python3`**, for the world import.
- **Alpha.** The debug commands are compiled in, and only the Operator can call them. A new alpha has
  no update path: it needs a new project folder and a new import. A project folder runs only with the
  Release that made it, and installing another Release makes `lyracore` run the new one. Stop the old
  Realm before you do that. If a [service](#keep-the-realm-running) starts your Realm, put the new
  folder's path in it. The
  [0.1 release notes](./release-notes-0.1.md) say what works and what does not.
- **Local only.** Everything binds to `127.0.0.1`. Read [Security](./lan-play.md#security) before you
  open a port.

## 1. Install

Download `install.sh` with the `curl` command in the [README](../README.md#quickstart). You can read
the script before you run it.

```bash
sh install.sh --release
```

Without `--release`, the script asks whether you want the Official Release or a Source Checkout.
With it, the script downloads the newest Official Release from
[GitHub Releases](https://github.com/LyraCoreProject/LyraCore/releases), checks its SHA-256, unpacks
it into `~/.local/share/lyracore/` and links `~/.local/bin/lyracore` to it. It never runs `sudo`.
`sh install.sh --version <version>` picks a Release by its version.

Run `command -v lyracore`. If it does not print the link you just installed, run
`export PATH="$HOME/.local/bin:$PATH"` in this shell and add it to your shell profile.

To install by hand, download `lyracore-<version>-linux-x86_64.tar.gz` and its `.sha256` from the
Release page, check it with `sha256sum -c`, unpack it anywhere and run its `bin/lyracore`.

## 2. Make a project folder

If another program uses HTTP port 3000, use `lyracore init my-realm --http-port 13001`
in place of the first command below. Choose a free port other than 3724 or 8085. The CLI
saves it in `.lyracore/project.json` and uses it for every command in that folder.
HTTP always listens on loopback.

```bash
lyracore init my-realm
cd my-realm
```

The project folder holds this Realm's data, keys and Packages. Run every later command inside it.

When you back up the Realm, include `.lyracore/native-owner-token` and `.lyracore/native-jwt/` with the
data. Never delete `native-owner-token`: it is the Operator credential of this Realm. If every copy
is lost, you cannot start this Realm again and must make a new one and import again.

## 3. Start the Realm

Check that ports 3724 and 8085 and your chosen HTTP port are free before you start.

```bash
lyracore start
```

`start` runs the Release's SpacetimeDB and publishes the Realm. It reports success only after the
world listener sends a WoW authentication challenge. On a slow machine, allow up to five minutes
for the database to open, time for the Module to publish, then up to five minutes for the world
listener.

`lyracore stop` saves every Character and stops the Realm. If it says that it did not save every
Character, read the log it names. The next start keeps Accounts, Characters and the imported world,
and places every creature again from its spawn data.
[What a restart ends](./native-operations.md#what-a-restart-ends) lists what does not survive.

`lyracore status` shows what runs. `lyracore logs` shows the end of the Host's logs, which are in
`.lyracore/logs/`.

`start` returns when the Realm is ready and leaves it running in the background. You can close the
terminal. The Realm does not start again after a reboot, and logging out can end it, depending on
your system. To [keep it running](#keep-the-realm-running), set up the service below once the world
is imported.

| Port | What listens |
| --- | --- |
| `127.0.0.1:3724` | Logon, where the client connects first |
| `127.0.0.1:8085` | World |
| `127.0.0.1:3000` | HTTP for the CLI by default, or the port you chose at setup |

## 4. Import the world

```bash
lyracore import --client-data /path/to/WoW-1.12.1/Data
```

Type `yes` after the licensing notice. The default `full-world` import uses the current
vmangos `db_latest` snapshot and your client's `Data/` folder. For a quicker look, add
`--world-profile alliance-single`.

Allow 15 to 30 minutes for the full world on 8 to 12 cores, and longer on fewer. We measured 13
minutes on 12 cores and about 30 on 8. Start with **20 GiB free** for the project.
A full import used 7.4 GiB in one run. For a workload like the alpha test, budget 5–6 GiB
for recovery history and leave room for the next snapshot, logs and growth.
The Native Host prunes history automatically. Check free space as the Realm grows.
The [disk policy](./operations/disk-policy.md) explains the estimate and how to keep full history.

The Realm needs about 4 GiB of memory during import. Leave extra memory for the importer
and other programs. Long stages print their name and elapsed time every 30 seconds.
[Time, memory and disk](./importing-the-world.md#time-memory-and-disk) has the measurements.

A finished import ends by saying that it is complete and that the content checks passed. Counts of
quest givers without quests or vendors without goods before that do not mean that it failed.

The first import turns collision on, and another import refuses to run while it is on. To import
again, first run the `set_vmap_enabled false` command that the refusal prints. Collision then stays off until
you run the `set_vmap_enabled true` command that the import prints.

Read `World Source findings` at the end for the snapshot commit and any content skipped
because of new upstream values. Run `lyracore import check` to confirm readiness.
[Importing the world](./importing-the-world.md#which-snapshot-it-uses) explains the
optional `--pinned` snapshot and when its download expires.

## 5. Create an account

```bash
lyracore account create admin
```

Use 1 to 16 printable ASCII characters for the password. Case does not matter. Running the
command again sets a new password. Account names grant no privileges. To give an Account GM
commands, create a Character on it, then run `lyracore character gm NAME true` in the project folder
with the name of that Character. The grant covers every Character on the Account.

In this alpha every new Account can use `.speed` and `.tele`. The
[release notes](./release-notes-0.1.md#what-does-not-work-or-not-yet) say how to turn them off.

## 6. Log in

1. In the client folder, open `realmlist.wtf`. Make it contain exactly:

   ```text
   set realmlist "127.0.0.1"
   ```

2. Start the client, log in with the account from step 5, pick the realm and create a character.

The client's login screen must show build 5875.

## Keep the Realm running

On Linux with systemd, let a user service start and stop the Realm. It then survives a logout and
starts again after a reboot.

1. Create `~/.config/systemd/user/lyracore.service`, with the full path of your project folder:

   ```ini
   [Unit]
   Description=LyraCore Realm

   [Service]
   Type=oneshot
   RemainAfterExit=yes
   WorkingDirectory=/home/you/my-realm
   ExecStart=%h/.local/bin/lyracore start
   ExecStop=%h/.local/bin/lyracore stop

   [Install]
   WantedBy=default.target
   ```

2. Stop the Realm that you started by hand, then hand it to the service:

   ```bash
   lyracore stop
   loginctl enable-linger
   systemctl --user daemon-reload
   systemctl --user enable --now lyracore
   ```

`enable-linger` lets your services run while you are logged out. From now on, use
`systemctl --user stop lyracore` and `systemctl --user start lyracore`. The service does not restart
a Realm that crashes, and systemd still calls it active then. `lyracore status` in the project folder
shows whether the Realm runs. After a crash, use `systemctl --user restart lyracore`, because `start`
does nothing while systemd calls the service active.

## Change the server with Packages

A Package adds or changes quests, items, creatures, spells and scripts. In the project folder:

```bash
lyracore packages add <folder, git URL or name>
lyracore packages apply
```

[Packages](../packages/README.md) says how to write one. A Package with Rust code changes the
Module itself. A Release cannot compile it, so it refuses the Package. Use
[Build from source](./quickstart-source.md) and `lyracore build` for that.

`lyracore packages new` and `lyracore client sync` also need a Source Checkout. With a Release, make
the Package folder yourself. A Release does not install a Package's client files.

## Next

- [Playing from another machine](./lan-play.md)
- [Troubleshooting](./troubleshooting.md)
- [CLI command reference](https://github.com/LyraCoreProject/lyracore-cli/blob/main/docs/commands.md#releases)
