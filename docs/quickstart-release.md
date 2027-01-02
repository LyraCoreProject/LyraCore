# Run the Official Release

This guide takes you from nothing to a Realm that runs from the Official Release, with the world
imported and a 1.12.1 client logged in. You do not need to install a compiler or a database. If you
want to change core systems, follow [Build from source](./quickstart-source.md) instead.

LyraCore is not affiliated with, endorsed by or sponsored by Blizzard Entertainment, Inc. World of
Warcraft is a trademark of Blizzard Entertainment, Inc. LyraCore ships no game client and no game
files: you need your own 1.12.1 client.

## Requirements and limits

- **Operating system:** the Official Release requires Linux x86_64 with glibc 2.35 or newer, such as
  Ubuntu 22.04, Debian 12 or Fedora 36 and later. On Windows, use WSL2.
  - Other Linux (glibc) and macOS machines, x86_64 or arm64, can build their own Release from a
    Source Checkout.
  - On Windows, install WSL2 and Ubuntu with
    [step 1 of the Windows guide](./windows.md#1-install-wsl2-and-ubuntu), then follow this page
    inside Ubuntu.
- **To install:** `curl`, `tar`, `gzip` and either `sha256sum` (coreutils) or `shasum`.
- **To run:** `lyracore start` requires OpenSSL 3 or newer and `ps` (package `procps` on Debian and
  Ubuntu, `procps-ng` on Fedora). `lyracore import` requires Python 3. The installer warns if these
  are missing.
- **Early release:**
  - The debug commands are compiled in. Only the Operator can call them.
  - You can [update a Realm](#update-the-realm) to a later Release. It keeps its database. A Realm of
    0.1 also moves to 0.2: read [From 0.1 to 0.2](./updating.md#from-01-to-02) first.
  - The [0.2 release notes](./release-notes-0.2.md) say what is new and what does not work yet.
- **Local only:** everything binds to `127.0.0.1`. You can let people you trust [play over your home
  network](./lan-play.md). Do not run LyraCore on a rented server or forward its ports to the internet:
  [it is not safe there](../SECURITY.md).

## 1. Install

1. Download the installer. You can read it before you run it.

   ```bash
   curl -sSfLO https://raw.githubusercontent.com/LyraCoreProject/LyraCore/v0.2.0/install.sh
   ```

2. Run it:

   ```bash
   sh install.sh --release
   ```

With `--release`, the script:

1. Checks this machine. If the Release cannot run here, or a tool that the script needs is missing,
   it stops and changes nothing.
2. Downloads the newest full Official Release from
   [GitHub Releases](https://github.com/LyraCoreProject/LyraCore/releases).
   It uses the newest prerelease while there is no full Release. Add `--prerelease` to include
   prereleases after that, or `--version VERSION` to select an exact Release.
3. Checks its SHA-256.
4. Unpacks it into `~/.local/share/lyracore/`.
5. Links `~/.local/bin/lyracore` to it.

The script never runs `sudo`. Without `--release`, it asks whether you want the Official Release or a
Source Checkout. To install a specific Release, run `sh install.sh --version <version>`.

Then run `command -v lyracore`. If it does not print the link you just installed, run
`export PATH="$HOME/.local/bin:$PATH"` in this shell and add that line to your shell profile.

If GitHub refuses to list the Releases, see
[Troubleshooting](./troubleshooting.md#the-installer-cannot-list-the-releases).

### Install by hand

1. Download `lyracore-<version>-linux-x86_64.tar.gz` and its `.sha256` file from the Release page.
2. Check the archive with `sha256sum -c`.
3. Unpack it in a folder that you keep. `lyracore update` puts later Releases beside it.
4. Run its `bin/lyracore`.

## 2. Make a project folder

**If another program uses HTTP port 3000,** run `lyracore init my-realm --http-port 13001` in place of
the first command below. Choose a free port other than 3724 or 8085. The CLI saves the port in
`.lyracore/project.json` and uses it for every command in that folder. HTTP always listens on
loopback.

```bash
lyracore init my-realm
cd my-realm
```

The project folder holds this Realm's data, keys and Packages. Run every later command inside it.

### What to back up

Everything is in the project folder. The Realm's data is in `.lyracore/native-data/`, its keys are
in `.lyracore/native-owner-token` and `.lyracore/native-jwt/`, the game rules that it runs are in
`.lyracore/rules/`, and the logs are in `.lyracore/logs/`.

Stop the Realm before you copy the folder. If a [service](#keep-the-realm-running) runs it, stop it
with `systemctl --user stop lyracore` first. Then, from the folder that holds `my-realm`, run:

```bash
(cd my-realm && lyracore stop) && (umask 077 && tar -czf my-realm-backup.tar.gz my-realm)
```

This puts the archive next to the project folder. Keep it outside that folder, and give each backup a
new name. `umask 077` makes a new archive readable only by you.

**Keep backups private.** They hold the Operator's credentials, the signing keys and the data that
protects every player's password.

**Never delete `native-owner-token`.** It is the Operator credential of this Realm. If every copy is
lost, you cannot start this Realm again. You must make a new one and import again.

### Restore a backup

A backup runs with the Release that ran the Realm when you made it, so that Release must be installed.
After the restore you can [update the Realm](#update-the-realm) again. A restore loses everything that
happened in the Realm after the backup.

1. Stop the Realm the way you run it: `lyracore stop` in the project folder, or
   `systemctl --user stop lyracore` for a service. If a damaged Realm makes this report an error,
   continue only when `lyracore status` shows that nothing runs.
2. In the folder that holds `my-realm`, move the current folder aside and unpack the archive, so that
   the project folder is back at its original path:

   ```bash
   mv my-realm my-realm-old
   tar -xzf my-realm-backup.tar.gz
   ```

3. Start the Realm the same way as before: `lyracore start` in `my-realm`, or
   `systemctl --user start lyracore`. A terminal that was open in the old folder is now in
   `my-realm-old`, so change to `my-realm` first.
4. Run `lyracore status` in `my-realm`, then log in and check your Characters.
5. Keep `my-realm-old` until you have checked the restored Realm. Then delete it.

## 3. Start the Realm

Check that ports 3724 and 8085 and your chosen HTTP port are free, then run:

```bash
lyracore start
```

`start` runs the Release's SpacetimeDB and publishes the Realm. It reports success only after the
world listener sends a WoW authentication challenge. On a slow machine, allow:

- up to five minutes for the database to open,
- then time to publish the game rules,
- then up to five minutes for the world listener.

`start` returns when the Realm is ready and leaves it running in the background, so you can close the
terminal. The Realm does not start again after a reboot, and logging out can end it, depending on your
system. To [keep it running](#keep-the-realm-running), set up the service described below after you
import the world.

| Port | What listens |
| --- | --- |
| `127.0.0.1:3724` | Logon, where the client connects first |
| `127.0.0.1:8085` | World |
| `127.0.0.1:3000` | HTTP for the CLI by default, or the port you chose at setup |

### Stop, restart and inspect

| Command | Effect |
| --- | --- |
| `lyracore stop` | Saves every Character and stops the Realm |
| `lyracore status` | Shows what runs |
| `lyracore logs` | Shows the end of the Host's logs, which are in `.lyracore/logs/` |

If `stop` says that it did not save every Character, read the log it names.

The next start keeps Accounts, Characters and the imported world, and places every creature again from
its spawn data. [What a restart ends](./native-operations.md#what-a-restart-ends) lists what does not
survive.

## 4. Import the world

```bash
lyracore import --client-data /path/to/WoW-1.12.1/Data
```

Type `yes` after the licensing notice.

The default import is `full-world`. It uses the vmangos snapshot that this version was tested with and
your client's `Data/` folder. For a quicker look, add `--world-profile alliance-single`.

### Time, disk and memory

The 0.2.0 candidate imported the full world in 5 minutes 36 seconds on the maintainer's test server.
The figures below come from 0.1.

- **Time:** the full world took about 15 minutes on 8 cores, about 10 of them for collision geometry.
- **Disk:** start with **20 GiB free** for the project. A full import used 7.4 GiB in one run. For a
  workload like our test, budget 5 to 6 GiB for recovery history and leave room for the next
  snapshot, logs and growth.
- **History pruning:** the Native Host prunes history automatically. Check free space as the Realm
  grows. The [disk policy](./operations/disk-policy.md) explains the estimate and how to keep full
  history.
- **Memory:** 8 GiB of memory is enough. During the import the Realm peaked at 3.7 GiB, and the
  importer used up to 3.4 GiB.

Long stages print their name and elapsed time every 30 seconds.
[Time, memory and disk](./importing-the-world.md#time-memory-and-disk) has the measurements.

### Check the result

A finished import ends by saying that it is complete and that the content checks passed. Before that
message, you may see counts of quest givers without quests or vendors without goods. These counts do
not mean that the import failed.

Read `World Source findings` at the end for the snapshot commit and any content skipped because of new
upstream values. Run `lyracore import check` to confirm readiness.

GitHub deletes the tested snapshot after 90 days.
[Importing the world](./importing-the-world.md#which-snapshot-it-uses) gives the date. It also explains
how to keep your copy, and how to import the newest snapshot instead.

### Import again

The first import turns collision on, and another import refuses to run while collision is on. To import
again:

1. Run the `set_vmap_enabled false` command that the refusal prints.
2. Run the import. Collision stays off.
3. Run the `set_vmap_enabled true` command that the import prints to turn collision back on.

## 5. Create an account

```bash
lyracore account create admin
```

The password must be 1 to 16 printable ASCII characters. Case does not matter in names and passwords,
so `admin` and `ADMIN` are the same Account. The command refuses a name that exists. To set a new
password for an Account, run:

```bash
lyracore account password admin
```

Account names grant no privileges. To give an Account GM commands:

1. Create a Character on the Account.
2. In the project folder, run `lyracore character gm NAME true`, where `NAME` is the name of that
   Character.

The grant covers every Character on the Account. It gives GM level 3. The player can create Items
and money, set levels, become invulnerable and change the XP rate for the whole Realm. Grant it only
to someone you would trust with every Character. It does not give access to the Operator's
credentials. [Chat commands](./commands.md) lists what each level can do.

**A new Account can use
[`.speed` and `.tele`](./commands.md#alpha-test-tools-or-gm-level-1-and-above) unless you turn that
off.** The [release notes](./release-notes-0.2.md#what-does-not-work-or-not-yet) say how.

### Change the Realm's name and type

The realm list in the client shows a new Realm as "LyraCore", with the type PvE. To change both, run
this in the project folder while the Realm runs:

```bash
lyracore sql "UPDATE game_realm SET name = 'Friday', realm_type = 1 WHERE id = 1"
```

The types are 0 for PvE, 1 for PvP, 6 for RP and 8 for RP-PvP. The type also sets the PvP rules of the
open world. With type 1 or 8, an Account can create Characters of only one faction. The change applies
at once, and the realm list follows within 20 seconds. The name, type and time zone stay when you
restart the Realm.

## 6. Log in

1. In the client folder, open `realmlist.wtf`. Make it contain exactly:

   ```text
   set realmlist "127.0.0.1"
   ```

2. Start the client. Its login screen must show build 5875.
3. Log in with the account from step 5, pick the realm and create a character.

## Keep the Realm running

On Linux with systemd, a user service can start and stop the Realm. The Realm then survives a logout
and starts again after a reboot or a crash.

1. Create `~/.config/systemd/user/lyracore.service`. Set `WorkingDirectory` to the full path of your
   project folder:

   ```ini
   [Unit]
   Description=LyraCore Realm
   StartLimitIntervalSec=1h
   StartLimitBurst=5

   [Service]
   Type=notify
   TimeoutStartSec=30min
   WorkingDirectory=/home/you/my-realm
   ExecStart=%h/.local/bin/lyracore start --foreground
   ExecStop=%h/.local/bin/lyracore stop
   Restart=on-failure
   RestartPreventExitStatus=78
   RestartSec=10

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

`enable-linger` lets your services run while you are logged out. If a start takes longer than 30 minutes,
systemd stops it and tries again. `lyracore start` itself waits up to five minutes for the database and
up to five minutes for the world listener, so a longer start normally means a publish that hangs.

From now on, use `systemctl --user stop lyracore` and `systemctl --user start lyracore`.

### Crashes

If the Host crashes or hangs for two minutes, the watchdog starts it again. This also works without a
service. A Character can be back at its [last save](./native-operations.md#what-a-restart-ends), usually
at most a minute and a half earlier.

**After eight crashes in a row, the Realm stays down.** This also applies to a full disk. The watchdog
waits 1, 2, 4, 8, 16, 32 and 60 seconds between starts. If the Host fails at once each time, it takes
about two minutes to reach the limit. When a Host runs for more than five minutes, its next crash counts
as the first one again.

1. Run `lyracore logs --all`. Look just above the last `(crash 1 of 8)` in `.lyracore/logs/spacetime.log`.
   That is where the first Host failed. All eight starts use the same file. After another `lyracore start`,
   look in `spacetime.log.1`. LyraCore keeps five previous files, through `spacetime.log.5`.
2. Correct the cause. If the disk is full, [free space first](./operations/disk-policy.md#recover-from-a-full-disk).
3. Without a service, run `lyracore start`. With the service, run `systemctl --user start lyracore`.

The watchdog returns status 78 after eight crashes or as soon as the Host returns 78. The service stays
down and `systemctl --user status lyracore` shows it as failed. Read `journalctl --user -u lyracore` for details.

For other failures, systemd tries again after 10 seconds. For example, the VPN address can be missing
at boot, or the system can kill the watchdog. You get five service starts in an hour, including your
own. If you reach that limit, run `systemctl --user reset-failed lyracore` before you start it again.

`systemctl --user stop lyracore` saves every Character and causes no restart. `lyracore stop` does the
same after the Realm has started. Use the service command while it is still starting.

### Change the service from 0.1.1 or 0.1.2

The old service can start the watchdog five times in an hour, with eight Host starts each time.
Add `RestartPreventExitStatus=78` under `[Service]` and run `systemctl --user daemon-reload`.

### Replace the service from 0.1.0

The service that this page described for 0.1.0 has `Type=oneshot`. It starts the Realm and leaves all
restarts to the watchdog. To replace it:

1. Install the newest Release with the commands in [step 1](#1-install).
2. In the project folder, stop the service and update the Realm. A folder that still runs 0.1.0 refuses
   the new service's command:

   ```bash
   systemctl --user stop lyracore
   lyracore update
   ```

3. Write the new `lyracore.service` from above. Keep your `WorkingDirectory`. If your `ExecStart` line
   has `--lan` or `--vpn`, keep that option too.
4. Run `systemctl --user daemon-reload`, then `systemctl --user start lyracore`.

## Update the Realm

An update moves a Realm to a later Release and keeps your Accounts, Characters, imported world, Packages
and World Editor edits. It first goes to the newest Release with the same first two version numbers, such
as from 0.2.0 to 0.2.1. When the Realm has that one, the next update offers the following version, such as
0.3.

**If your Realm runs 0.1,** read [From 0.1 to 0.2](./updating.md#from-01-to-02) before you update.
[Updating a Realm](./updating.md) also says what other versions need.

**If your Realm runs 0.1.0,** install the newest Release first, with the commands in
[step 1](#1-install). 0.1.0 cannot download an update itself. You need not stop the Realm for the
install: a project folder keeps its own Release until you update it.

**Keep players out until the update finishes.** They can log in while the update applies Packages
and checks the world. If the update puts the copy back, they lose what they did since then.

1. See what the update will do. This changes nothing:

   ```bash
   lyracore update --check
   ```

2. Update, in the project folder:

   ```bash
   lyracore update
   ```

3. If the Realm was stopped before the update, start it. Log in and check your Characters.

If a [service](#keep-the-realm-running) runs the Realm, the update prints three commands and stops. Run
those instead. They stop the service, update the Realm and start the service again.

The update downloads the newest Release if you do not have it, and checks its SHA-256. Then it stops
the Realm, copies the Realm's data and keys, and starts the new Release. It asks for enough free disk
for the copy plus 2 GiB before it stops anything. At the end the Realm runs or stands still, as it did before.

On the way from 0.1 to 0.2, the update checks for a [damaged log](./updating.md#the-update-says-that-a-log-is-damaged)
before it makes the copy. If you do not agree to go on, the Realm stays stopped.

**If the new Release fails to start or a Package or world check fails,** the update tries to put the
copy back. It restarts the old Release only if the Realm ran before. The message names the logs and
any folder with data from the failed update. Delete that folder when you no longer need it.

**After an interruption,** run `lyracore update` again. If the Realm is stopped afterwards, start it with
`lyracore start`. The second run finishes a restore already in progress.
Otherwise, once players could have used the new Release, it keeps the current data even if a step
fails. If a Package or the world check fails, fix the problem, then run `lyracore packages apply`
and `lyracore import check`.

The copy stays in `.lyracore/backups/previous/` until the next successful update replaces it. It is on
the same disk, so it does not replace [your own backup](#what-to-back-up). You can delete it after you
have checked the Realm.

Let other commands in the project folder end before you update, such as `lyracore import` or
`lyracore packages apply`. The update refuses to begin while one of them runs, but it cannot see the
commands of 0.1.0.

Keep the old Release until every project folder has moved to a later one. `lyracore --version` in a
project folder shows which Release runs it. The
[command reference](https://github.com/LyraCoreProject/lyracore-cli/blob/main/docs/commands.md#update-a-project-folder)
lists every step.

## Change the server with Packages

On an Official Release, a Package can add or change spells and add scripts. It cannot add or change
quests, items or creatures. In the project folder, run:

```bash
lyracore packages add <folder, git URL or name>
lyracore packages apply
```

[Packages](../packages/README.md) explains how to write one. While you write one, run
`lyracore packages watch`. It applies the spells and scripts in `packages/` again after each save, and
players stay online. Edit the copy in `packages/`, not the folder that you added it from.

A Release has these limits:

- It has no live reload of Rust code. `lyracore dev watch` compiles Rust, so it needs a
  [Source Checkout](./quickstart-source.md). `lyracore packages apply` and the World Editor still
  change spells, scripts, spawns, items and creatures in the running Realm.
- It refuses a Package with Rust code. Such a Package changes the game rules themselves, and a Release
  cannot compile it. [Build your own Release from source](./quickstart-source.md) for that, with
  `lyracore build --version 0.2.0+myname`.
- `lyracore packages new` and `lyracore client sync` need a Source Checkout. With a Release, make the
  Package folder yourself.
- It does not install a Package's client files.

## Edit the world

The Release contains the [World Editor](./world-editor.md) for spawns, items, creatures and spells.
With the Realm running, run `lyracore editor` in the project folder. It needs [WebKitGTK
4.1](./world-editor.md#on-the-official-release), and the command names the package if it is missing.

## Uninstall

Deleting the project folder deletes the Realm, with every Account and Character. Make a
[backup](#what-to-back-up) first if you want to keep them.

1. If you made a [service](#keep-the-realm-running), stop it and remove it:

   ```bash
   systemctl --user disable --now lyracore
   rm ~/.config/systemd/user/lyracore.service
   systemctl --user daemon-reload
   ```

   The service setup also ran `loginctl enable-linger`. To undo that, run `loginctl disable-linger`,
   but only if no other user service of yours must run while you are logged out.
2. If the Realm is running, run `lyracore stop` in the project folder. Skip this step if you never
   started it.
3. Delete the project folder. It also holds the downloaded world database, in `.import/`.
4. Delete the installed Releases and the link. **This deletes every installed Release**, and another
   project folder cannot run without its Release:

   ```bash
   rm -r ~/.local/share/lyracore/releases
   rm ~/.local/bin/lyracore
   ```

   - To delete only one Release, delete its folder in `releases/`. Keep the link if
     `readlink ~/.local/bin/lyracore` shows a Release that you keep.
   - If you set `LYRACORE_HOME` when you installed, the Releases are in `$LYRACORE_HOME/releases`.
   - If you [installed by hand](#install-by-hand), delete the folder that you unpacked, and any link
     to it that you made.
5. Run `rmdir ~/.local/share/lyracore`, or `rmdir "$LYRACORE_HOME"` if you set it, to remove the folder
   if it is empty. Run `hash -r` or open a new shell so that the shell forgets the launcher.
6. If you added the `PATH` line to your shell profile only for LyraCore, remove it.
7. If you used the World Editor, delete its cache and its settings. The cache also holds a copy of
   each spawn edit that you saved. If you use Meld without LyraCore too, keep both folders, because it
   shares them.

   ```bash
   rm -r ~/.cache/Meld ~/.config/Meld
   ```

## Licences

LyraCore's own programs and game rules are under MIT or Apache 2.0, at your option. A Release also
contains the work of others:

- **SpacetimeDB 2.14, modified by LyraCore.** SpacetimeDB is under the
  [Business Source License 1.1](https://github.com/clockworklabs/SpacetimeDB/blob/v2.14.0/LICENSE.txt),
  which is not an open source licence. Its Additional Use Grant says:

  > You may make use of the Licensed Work provided your application or service uses the Licensed
  > Work with no more than one SpacetimeDB instance in production and provided that you do not use
  > the Licensed Work for a Database Service.
  >
  > A “Database Service” is a commercial offering that allows third parties (other than your
  > employees and contractors) to access the functionality of the Licensed Work by creating tables
  > whose schemas are controlled by such third parties.

  If you run a Realm for others, read the licence. A Release has it in
  `licenses/SpacetimeDB-LICENSE.txt`.
- **Bun and the World Editor (Meld).** Each is under its own licence.

The folder `licenses/` in a Release lists the Rust crates and npm packages by name and version. It
holds the licence texts of the native libraries and the World Editor's own notices, and says where
the source of the copyleft parts is. Bun is included as its upstream binary, with its own licence
file. We do not claim a complete list of what that binary contains.

The files [`native-host/*.patch`](../native-host) in this repository contain SpacetimeDB source,
which stays under the Business Source License. Three of them also contain Cranelift and Wasmtime
source, which stays under Apache 2.0 with the LLVM exception.

## Next

- [Playing from another machine](./lan-play.md)
- [Troubleshooting](./troubleshooting.md)
- [CLI command reference](https://github.com/LyraCoreProject/lyracore-cli/blob/main/docs/commands.md#releases)
