# Build from source

In five steps, this page gives you a Source Checkout, a local Realm and a 1.12.1 client logged in to
it. To run a server without the toolchains, use the [Official Release](./quickstart-release.md)
instead.

This is also the install for [live reload](./development-reload.md). When you save a Rust file, most
changes go into the running Realm while you stay logged in.

Before you start:

- **You bring the client.** LyraCore ships no game client and no game data. You need your own World
  of Warcraft client, version 1.12.1, build 5875. This project is not affiliated with, endorsed by
  or sponsored by Blizzard Entertainment, Inc.; *World of Warcraft* is their trademark.
- **Linux and macOS are supported.** On Windows, follow the [Windows guide](./windows.md) first, then
  follow this page inside Ubuntu.
- **This setup is for local development only.** Everything here binds to `127.0.0.1`. Read
  [Security](./lan-play.md#security) before you open a port.

## 1. Install

Download `install.sh` with the `curl` command in the [README](../README.md#quickstart). You can read
the script before you run it. Then run:

```bash
sh install.sh --source
cd LyraCore
```

With `--source`, the installer sets up a Source Checkout. Without it, the same script asks whether
you want the Official Release or a Source Checkout.
Both modes use the same published Release version. Pass `--source --version VERSION` to select an
exact tag, including when you download `install.sh` from an older tag's raw URL.

With `--source`, the installer:

- Checks out the Release tag in `./LyraCore`. It refuses to continue if `./LyraCore` already exists.
- Puts a `lyracore` launcher in `~/.local/bin`.
- Checks the [requirements](./requirements.md).
- Offers to install Rust and SpacetimeDB 2.14.0 if they are missing.

It never runs `sudo`. If a system package is missing, it prints what to install and stops: an
`apt-get` line on Ubuntu and Debian, or `brew` or `xcode-select` lines on macOS. Install the package
and run the installer again.

If the installer tells you to start a new shell, do that before step 2.

### If the Official Release is already installed

The installer keeps the Official Release's `lyracore` launcher and ends with an error after the
clone. The checkout is ready. Inside it, use `./lyracore` instead of `lyracore`.

### Run without a terminal

A run without a terminal cannot prompt. If something is still missing, answer every prompt in
advance:

```bash
sh install.sh --source --yes
```

### Set up without the installer

To set up with a plain `git clone`, see
[Without the installer](./requirements.md#without-the-installer).

## 2. Check the machine

```bash
lyracore doctor
```

The output starts and ends as shown below. The omitted lines cover optional tools, the client data,
and the Python, Rust toolchain and OpenSSL that build and start the Native Host.

```text
  ✓ project layout   /home/you/LyraCore
  ✓ Rust             1.97.1 (requires 1.97.1)
  ✓ Cargo            cargo 1.97.1 (c980f4866 2026-06-30)
  ✓ SpacetimeDB      2.14.0 (requires 2.14.0)
  ...
  ✓ WASM target      wasm32-unknown-unknown installed
  ...
  ✓ ports            3000, 3724, 8085 free
  ...

doctor: ready for `lyracore dev up`.
```

| Mark | Meaning |
| --- | --- |
| `✗` | Blocks `dev up`. The line says how to fix the problem. |
| `⚠` | Information only. A busy port is usually your own stack, and a new machine has no Bun and no client data path yet. |

**Check the SpacetimeDB line in the `doctor` output yourself.** `dev up` needs exactly SpacetimeDB 2.14.0, but `doctor`
also accepts a newer version. For version errors, see
[Troubleshooting](./troubleshooting.md#doctor-says-a-version-is-wrong).

## 3. Start the Realm

```bash
lyracore dev up
```

The first run downloads and compiles SpacetimeDB for the Native Host. It therefore needs the internet
and takes much longer than later runs. Compilation uses three jobs at a time; set `CARGO_BUILD_JOBS`
to change that.

`dev up` then starts one SpacetimeDB process and publishes one Shard named `lyracore`. These ports
listen:

| Port | What listens |
| --- | --- |
| `127.0.0.1:3724` | Logon, where the client connects first |
| `127.0.0.1:8085` | World |
| `127.0.0.1:3000` | HTTP, for the CLI and the World Editor |

`dev up` reports success only after it has read a WoW authentication challenge from the world
listener. Running it again reuses a healthy Realm.

To stop the Realm, run `lyracore dev down`. It saves every Character and stops the process. The next
start keeps the Realm's data and places every creature again from its spawn data.
[Running a local Realm](./local-realm.md) lists the files to keep.

## 4. Create an account

```bash
lyracore account create admin
```

The command asks for a password at a hidden prompt.

- The password is at most 16 bytes, which is the 1.12.1 client's own limit.
- The client uppercases the name and the password. As a result, `admin` becomes `ADMIN` and the
  password is not case-sensitive.
- Use ASCII only.
- The command refuses a name that exists. To set a new password, run `lyracore account password admin`.

For a script, pass the password on stdin. The command never accepts a password as an argument.

```bash
printf 'secret' | lyracore account create admin --password-stdin
```

## 5. Log in

1. In the client folder, open `realmlist.wtf`. It is in the client root or under `Data/<locale>/`.
   Make it contain exactly:

   ```text
   set realmlist "127.0.0.1"
   ```

2. Start the client and log in with the account from step 4.
3. Pick the realm and create a character.

### Client build

The client's login screen shows its build number, which must read 5875. The Realm refuses any other
build at logon and answers that the game version is not valid.

### Client platform

- **Linux:** a client on the same machine runs under a recent Wine. If frames dip, use DXVK with the
  client's Direct3D 9 backend.
- **macOS:** no client setup is tested. Run the client on [another machine](./lan-play.md).

## What you logged in to

The world of the new Realm is empty. You can create a Human Warrior and walk, but there are no
creatures, objects or quests. To fill the world, see
[Importing the world](./importing-the-world.md).

## Next

- [Importing the world](./importing-the-world.md)
- [Development reload](./development-reload.md): change Module code while you stay logged in.
- [Packages](../packages/README.md): add your own scripts, spell changes and Rust code.
- [World Editor](./world-editor.md)
- [Playing from another machine](./lan-play.md)
- [Running a local Realm](./local-realm.md): everyday commands and updates.
- [Troubleshooting](./troubleshooting.md)
- [Making a Release](./releasing.md): `lyracore build` turns your checkout into a Release.
- [CLI command reference](https://github.com/LyraCoreProject/lyracore-cli/blob/main/docs/commands.md)

## Contributing and support

- To contribute, start with [`CONTRIBUTING.md`](../CONTRIBUTING.md).
- Questions go through [`SUPPORT.md`](../SUPPORT.md).
- Report a security problem in a private message to a maintainer on the
  [LyraCore Discord](https://discord.gg/Gakp3XF3D4), never in a public issue.
  [`SECURITY.md`](../SECURITY.md) says what counts as a security problem.
