<p align="center"><img src="./lyracore-icon-light.svg" alt="LyraCore" width="140"><h1 align="center">LyraCore</h1><h3 align="center">A vanilla server built for change
</h3></p>


LyraCore is a World of Warcraft 1.12.1 server written in Rust. The Native Host loads the rules as a
native library and keeps the live world in memory, while
[SpacetimeDB](https://spacetimedb.com/) stores what must survive a restart.

You add content with Packages, without editing core files, and players connect with an unmodified client.

We want LyraCore to be the easiest 1.12.1 server to change and the fastest one to run. With 301 players who
move, 0.2 uses less CPU than vMaNGOS. The [release notes](./docs/release-notes-0.2.md#speed) have the
numbers and their limits.

[Website](https://lyracoreproject.github.io/) · [Docs](https://lyracoreproject.github.io/docs/) · [Discord](https://discord.gg/Gakp3XF3D4)

> **An early release for people you trust.**
> Run LyraCore on your own machine, or on a home network of people you trust. Do not host a public
> Realm: a modified client can cheat its movement, several players together can slow the Realm for
> everyone, and traffic is not encrypted beyond the client's own packet headers. Never expose the
> HTTP, logon or world port (3000, 3724 and 8085 by default) to the internet.
> [`SECURITY.md`](./SECURITY.md) says what is and is not safe.

## Quickstart

You need a World of Warcraft 1.12.1 client, build 5875. None is distributed here.

```bash
curl -sSfLO https://raw.githubusercontent.com/LyraCoreProject/LyraCore/v0.2.0/install.sh
```

This downloads the installer and runs nothing. You can read it first. Then choose one of the two
installs below. The Official Release runs a Realm with nothing to compile. A Source Checkout is for
changing LyraCore itself. Only a Source Checkout has
[live reload](./docs/development-reload.md): `lyracore dev watch` puts most Rust changes into the
running Realm when you save.

### Run LyraCore

Download the Official Release. Without touching the source, you can still use Packages to add or
change spells and to add scripts. They cannot add or change quests, items or creatures. The
[World Editor](./docs/world-editor.md), which the Release contains, moves spawns and edits items,
creatures and spells.

```bash
sh install.sh --release
lyracore init my-realm && cd my-realm
lyracore start                                               # start the Realm
lyracore import --client-data "/path/to/WoW-1.12.1/Data"     # the world, from vmangos and your client
lyracore account create admin                                # a login for your client
```

- The Official Release requires Linux x86_64 with glibc 2.35 or newer. On Windows, use WSL2: see
  [`docs/windows.md`](docs/windows.md).
- Install `curl`, `tar`, `gzip` and either `sha256sum` (coreutils) or `shasum`.
- `lyracore start` requires OpenSSL 3 or newer and `ps` (package `procps` on Debian and Ubuntu,
  `procps-ng` on Fedora). `lyracore import` requires Python 3. The installer warns if these are
  missing.
- A Realm moves to a later Release with `lyracore update`. A 0.1 Realm [moves to
  0.2](./docs/updating.md#from-01-to-02) and keeps its database.

If your shell does not find `lyracore`, run `export PATH="$HOME/.local/bin:$PATH"` and add that line
to your shell profile.

Point your client's `realmlist.wtf` at `127.0.0.1` and log in.
[Run the Official Release](./docs/quickstart-release.md) has every step. The
[0.2 release notes](./docs/release-notes-0.2.md) say what does not work yet, and
[Chat commands](./docs/commands.md) lists the player and GM commands.

The installer selects the newest full Release, or the newest prerelease while there is no full
Release. Use `--prerelease` to include prereleases, or `--version VERSION` to select an exact version.

### Change core systems

Clone the source. When you are done, [build a Release](./docs/releasing.md#build-one) to run on a
server or share. For example, run `lyracore build --version 0.2.0+myname` for a checkout of 0.2.0.

```bash
sh install.sh --source
cd LyraCore
lyracore doctor    # is this machine ready?
lyracore dev up    # build and start the local Realm
```

With `--source`, the script checks out the same selected Release tag and offers to install Rust and
SpacetimeDB 2.14.0. Nothing needs root. On Windows, use WSL2 with Ubuntu; see
[`docs/windows.md`](docs/windows.md). [Build from source](./docs/quickstart-source.md) has every
step, and [importing the world](./docs/importing-the-world.md) says what the import loads and how
long it takes.

## Can I use my existing client?

Yes. An unmodified 1.12.1 client, build 5875, is the only client LyraCore supports. Nothing is
patched, no launcher is replaced, and no addon is required. Other 1.12.x builds fail at the logon
challenge or during the handshake.

## Packages

A Package is a folder under `packages/` that adds content to the realm. It can hold Runtime Scripts
in TypeScript, spell changes, client addons, Rust code, or any mix of these.

```bash
lyracore packages add example-script    # install an official one
lyracore packages apply                 # build and activate enabled Packages
lyracore packages watch                 # apply spells and scripts again after each save
```

These commands work on the Official Release and in a Source Checkout. Two others need a Source
Checkout: `lyracore packages new my-package` starts your own Package, and
`lyracore packages add playerbots` installs Playerbots, which contains Rust code.

The official Packages live in [LyraCoreProject/packages](https://github.com/LyraCoreProject/packages).
[Applying packages](./packages/README.md#applying-packages) explains what the command changes.
[`docs/package-api.md`](./docs/package-api.md) lists what a Package's Rust code may call. Only a
Package with Rust can change more than spells and scripts on the server. It changes the Module, so it
needs the source. You can [build a Custom Release](./docs/releasing.md#build-one) that carries it.

## Architecture

Unmodified WoW 1.12.1 clients connect to the Native Host's logon and world TCP listeners. The
SpacetimeDB Module owns authentication decisions, request handling, gameplay, area of interest (AOI)
and packet construction. The host handles sockets, entropy, framing, ciphers and ordered delivery.
One Shard holds the Realm's Accounts, Characters, maps, Instances and shared state.

```mermaid
flowchart TD
    Client[WoW 1.12.1 client] -->|WoW TCP protocol| Transport
    subgraph Host[Native Host / SpacetimeDB process]
        Transport[Sockets and transport] -->|In-process requests| Module[Module: gameplay, AOI and packets]
        Module -->|Ordered delivery instructions| Transport
        Module <--> Realm[One Shard for the Realm]
    end
```

[`docs/architecture.md`](./docs/architecture.md) has the details.

## Contributing

Anyone can open an issue or a pull request. Start with [`CONTRIBUTING.md`](./CONTRIBUTING.md). It
names the three required reads and explains how to file an issue or a pull request.
[`docs/quickstart-source.md`](./docs/quickstart-source.md) goes from a clone to a connected client.

To lend your agent, run `git clone https://github.com/LyraCoreProject/LyraCore && cd LyraCore`,
start the agent in that folder and paste:

```text
Follow .claude/skills/contribute-fix/SKILL.md from start to finish: set up this machine, claim an open task, fix it and open the pull request.
```

It claims a known gap or an issue labelled `ready-for-agent`, fixes it and opens the pull request.
[`CONTRIBUTING.md`](CONTRIBUTING.md#lending-your-agent) has the details.

## Credits

LyraCore is an independent implementation, not a fork or port of another emulator. It relies on
knowledge and data from other projects: [wowdev.wiki](https://wowdev.wiki) for wire formats, the
gtker crates as dependencies, and vMaNGOS, cMaNGOS and mangoszero as references for which packets
a client needs and in what order. Without these projects, none of this would be possible.

LyraCore is not affiliated with, endorsed by or sponsored by Blizzard Entertainment, Inc. World of
Warcraft is a trademark of Blizzard Entertainment, Inc. LyraCore ships no game client and no game
files: you need your own 1.12.1 client.

## License

LyraCore's own programs and Module are under [MIT](./LICENSE-MIT) or [Apache 2.0](./LICENSE-APACHE),
at your option. A Release also contains the work of others:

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

The files [`native-host/*.patch`](./native-host) in this repository contain SpacetimeDB source,
which stays under the Business Source License. Its full text is in
[`native-host/SpacetimeDB-LICENSE.txt`](./native-host/SpacetimeDB-LICENSE.txt). Three of the patch
files also contain Cranelift and Wasmtime source, which stays under Apache 2.0 with the LLVM
exception.
