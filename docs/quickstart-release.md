# Run the Official Release

A Realm from the Official Release, the world imported, and a 1.12.1 client logged in to it. You
install no compiler and no database. To change core systems instead, see
[Build from source](./quickstart-source.md).

- **Linux x86_64 with glibc 2.35 or later**, such as Ubuntu 22.04, Debian 12 or Fedora 36 and later.
  Other machines can build their own Release from a Source Checkout. On Windows, follow the
  [Windows guide](./windows.md) first, then this page inside Ubuntu.
- **OpenSSL 3 or newer** on your PATH, for the keys that `lyracore start` creates.
- **`python3`**, for the world import.
- **Alpha.** The debug commands are compiled in, and only the Operator can call them. A new alpha has
  no update path: it needs a new project folder and a new import. The
  [0.1 release notes](./release-notes-0.1.md) say what works and what does not.
- **Local only.** Everything binds to `127.0.0.1`. Read [Security](./lan-play.md#security) before you
  open a port.

## 1. Install

```bash
curl -sSfL https://raw.githubusercontent.com/LyraCoreProject/LyraCore/main/install.sh | sh -s -- --release
```

Without `--release`, the script asks whether you want the Official Release or a Source Checkout.
With it, the script downloads the newest Official Release from
[GitHub Releases](https://github.com/LyraCoreProject/LyraCore/releases), checks its SHA-256, unpacks
it into `~/.local/share/lyracore/` and links `~/.local/bin/lyracore` to it. It never runs `sudo`.
`sh -s -- --version 0.1.0-alpha.1` picks a Release by its version. To read the script first,
download it and run `sh install.sh --release`.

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

## 3. Start the Realm

Check that ports 3724 and 8085 and your chosen HTTP port are free before you start.

```bash
lyracore start
```

`start` runs the Release's SpacetimeDB and publishes the Realm. It reports success only after the
world listener sends a WoW authentication challenge. On a slow machine, allow up to five minutes
for HTTP to start, time for the Module to publish, then up to five minutes for the world listener.
`lyracore stop` stops it and keeps its data.
`lyracore status` and `lyracore logs` show what runs.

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

Allow about an hour for the full world. Start with **20 GiB free** for the project.
A full import used 7.4 GiB in one run. For a workload like the alpha test, budget 5–6 GiB
for recovery history and leave room for the next snapshot, logs and growth.
The Native Host prunes history automatically. Check free space as the Realm grows.
The [disk policy](./operations/disk-policy.md) explains the estimate and how to keep full history.

The Realm needs about 4 GiB of memory during import. Leave extra memory for the importer
and other programs. Collision geometry took about 50 minutes in
[one measured run](./importing-the-world.md#time-memory-and-disk). Long stages print
their name and elapsed time every 30 seconds.

Read `World Source findings` at the end for the snapshot commit and any content skipped
because of new upstream values. Run `lyracore import check` to confirm readiness.
[Importing the world](./importing-the-world.md#which-snapshot-it-uses) explains the
optional `--pinned` snapshot and when its download expires.

## 5. Create an account

```bash
lyracore account create admin
```

Use 1 to 16 printable ASCII characters for the password. Case does not matter. Running the
command again sets a new password. Account names grant no privileges. To give a character
GM commands after you create it, run `lyracore character gm NAME true` in the project folder.

## 6. Log in

1. In the client folder, open `realmlist.wtf`. Make it contain exactly:

   ```text
   set realmlist "127.0.0.1"
   ```

2. Start the client, log in with the account from step 5, pick the realm and create a character.

The client's login screen must show build 5875.

## Change the server with Packages

A Package adds or changes quests, items, creatures, spells and scripts. In the project folder:

```bash
lyracore packages add <folder, git URL or name>
lyracore packages apply
```

[Packages](../packages/README.md) says how to write one. A Package with Rust code changes the
Module itself. A Release cannot compile it, so it refuses the Package. Use
[Build from source](./quickstart-source.md) and `lyracore build` for that.

## Next

- [Playing from another machine](./lan-play.md)
- [Troubleshooting](./troubleshooting.md)
- [CLI command reference](https://github.com/LyraCoreProject/lyracore-cli/blob/main/docs/commands.md#releases)
