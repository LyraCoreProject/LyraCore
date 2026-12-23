# Build from source

A Source Checkout, a local Realm and a 1.12.1 client logged in to it, in five steps. To run a
server without the toolchains, use the [Official Release](./quickstart-release.md) instead.

- **You bring the client.** LyraCore ships no game client and no game data. You need your own World
  of Warcraft client, version 1.12.1, build 5875. This project is not affiliated with, endorsed by
  or sponsored by Blizzard Entertainment, Inc.; *World of Warcraft* is their trademark.
- **Linux and macOS.** On Windows, follow the [Windows guide](./windows.md) first, then this page inside
  Ubuntu.
- **Local development only.** Everything here binds to `127.0.0.1`. Read
  [Security](./lan-play.md#security) before you open a port.

## 1. Install

```bash
curl -sSfL https://raw.githubusercontent.com/LyraCoreProject/LyraCore/main/install.sh | sh -s -- --source
cd LyraCore
```

Without `--source`, the same script asks whether you want the Official Release or a Source
Checkout. With it, the installer clones the repository into `./LyraCore` and puts a `lyracore`
launcher in `~/.local/bin`. It checks the [requirements](./requirements.md) and offers to install Rust and
SpacetimeDB 2.14.0 if they are missing. It never runs `sudo`. A missing system package prints the
`apt-get` line for you to run. It refuses a `./LyraCore` that already exists.

A piped run cannot prompt. If something is still missing, answer every prompt in advance:

```bash
curl -sSfL https://raw.githubusercontent.com/LyraCoreProject/LyraCore/main/install.sh | sh -s -- --source --yes
```

To read the script before you run it:

```bash
curl -sSfLO https://raw.githubusercontent.com/LyraCoreProject/LyraCore/main/install.sh
less install.sh && sh install.sh --source
```

To set up with a plain `git clone`, see
[Without the installer](./requirements.md#without-the-installer).

## 2. Check the machine

```bash
lyracore doctor
```

```text
  ✓ project layout   /home/you/LyraCore
  ✓ Rust             1.97.1 (requires 1.97.1)
  ✓ Cargo            cargo 1.97.1 (c980f4866 2026-06-30)
  ✓ SpacetimeDB      2.14.0 (requires 2.14.0)
  ✓ WASM target      wasm32-unknown-unknown installed
  ✓ ports            3000, 3724, 8085 free

doctor: ready for `lyracore dev up`.
```

A `✗` line blocks `dev up` and says how to fix it. A `⚠` line is information: a busy port is
usually your own stack. [Troubleshooting](./troubleshooting.md#doctor-says-a-version-is-wrong)
covers the version errors.

## 3. Start the Realm

```bash
lyracore dev up
```

The first run builds the Native Host. It then starts one SpacetimeDB process and publishes one
Shard named `lyracore`.

| Port | What listens |
| --- | --- |
| `127.0.0.1:3724` | Logon, where the client connects first |
| `127.0.0.1:8085` | World |
| `127.0.0.1:3000` | HTTP, for the CLI and the World Editor |

`dev up` reports success only after it has read a WoW authentication challenge from the world
listener. Running it again reuses a healthy Realm. `lyracore dev down` stops the process and keeps
its data. [Running a local Realm](./local-realm.md) lists the files to keep.

## 4. Create an account

```bash
lyracore account create admin
```

The command asks for a password at a hidden prompt.

- The password is at most 16 bytes, which is the 1.12.1 client's own limit.
- The client uppercases the name and the password, so `admin` becomes `ADMIN` and the password is
  not case-sensitive. Use ASCII only.
- Running the command again for the same name sets a new password.

For a script, pass the password on stdin. It is never accepted as an argument:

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

The client's login screen shows its build number, and it must read 5875. Other builds fail at the
logon challenge or drop during the handshake, with no error message.

A client on the same Linux machine runs under a recent Wine. If frames dip, use DXVK with the
client's Direct3D 9 backend. No macOS client setup is tested; on macOS, run the client on
[another machine](./lan-play.md).

## What you logged in to

The new Realm holds a fixture, not a zone: a few demo creatures, one questgiver, a gather node or
two, and a flight master with one short test route. [Importing the world](./importing-the-world.md)
replaces it with the Alliance early game.

## Next

- [Importing the world](./importing-the-world.md)
- [Development reload](./development-reload.md): change Module code while you stay logged in.
- [Packages](../packages/README.md): add your own scripts and data.
- [World Editor](./world-editor.md)
- [Playing from another machine](./lan-play.md)
- [Running a local Realm](./local-realm.md): everyday commands and updates.
- [Troubleshooting](./troubleshooting.md)
- [Making a Release](./releasing.md): `lyracore build` turns your checkout into a Release.
- [CLI command reference](https://github.com/LyraCoreProject/lyracore-cli/blob/main/docs/commands.md)

To contribute, start with [`CONTRIBUTING.md`](../CONTRIBUTING.md). Questions go through
[`SUPPORT.md`](../SUPPORT.md). Report a security problem in a private message to a
maintainer on the [LyraCore Discord](https://discord.gg/wxWHS3Tbj), never in a public issue.
[`SECURITY.md`](../SECURITY.md) says what counts as one.
