# Requirements

`install.sh --source` checks that the tools on this page are present and that OpenSSL and SpacetimeDB
have the right version. It offers to install Rust and SpacetimeDB for you.

Read this page if the installer or `lyracore doctor` reports something missing, or if you want to set
up by hand.

The rest of this page is about a Source Checkout. The Official Release needs only this:

- The Official Release requires Linux x86_64 with glibc 2.35 or newer. On Windows, use WSL2.
- Install `curl`, `tar`, `gzip` and either `sha256sum` (coreutils) or `shasum`.
- `lyracore start` requires OpenSSL 3 or newer and `ps` (package `procps` on Debian and Ubuntu,
  `procps-ng` on Fedora). `lyracore import` requires Python 3. The installer warns if these are
  missing.

## Tools

| Requirement | Version | Notes |
| --- | --- | --- |
| Rust | 1.97.1 | Install through rustup. `rust-toolchain.toml` pins the version. On the first `cargo` command in the checkout, rustup fetches it. It also fetches the target `wasm32-unknown-unknown`, which only some checks of this repository use. No lower version builds. |
| SpacetimeDB CLI | exactly 2.14.0 | `module/Cargo.toml` pins `spacetimedb = "=2.14.0"`. |
| git, curl, a C toolchain | any current | Used for cloning, running the SpacetimeDB installer and linking the Native Host. |
| python3 | 3.11 or newer | `dev up` runs `native-host/prepare-host.py` to build the Host, and `lyracore import` also needs `python3`. Neither checks the version. The repository's own test scripts need 3.11. |
| openssl | OpenSSL 3 or newer | `dev up` uses this command to create its signing keys. LibreSSL is refused. |

The [World Editor](./world-editor.md#in-a-source-checkout) is optional and needs more tools: make,
Go and Bun, and on Linux also pkg-config and the GTK 3 and WebKitGTK 4.1 development packages.
`lyracore editor` checks for them on its first run.

To build the rules, keep about 6 GiB of memory free. The first `dev up` and `lyracore build` compile them. A
machine with 8 GiB is therefore at its limit in a Source Checkout: stop other programs, and stop a Realm that
runs.

For a Realm with the full world, 8 GiB of memory is enough, also during the import.
Keep about 3 GB of RAM free for the Native Host while the Realm runs. With 301 players it used about 2.7 GB.
`lyracore import` does not load the path data (`mmaps`) of vMaNGOS unless you
[add it](./data-ingestion.md#geometry-generations). With this data for both continents, the Host used about
4.2 GB. We have not measured the memory of an import with it. If the machine moves Host memory to swap, the Realm
can stall for a moment at each snapshot.
[Time, memory and disk](./importing-the-world.md#time-memory-and-disk) says how much disk space to
leave free.

The Native Host builds with the same Rust version, 1.97.1, pinned in
`native-host/rust-toolchain.toml`. If rustup does not have it, `dev up` installs it.

The first `dev up` needs an internet connection, because it also downloads SpacetimeDB's source and
the Rust crates.

## Ubuntu 24.04

Install the system packages:

```bash
sudo apt-get update
sudo apt-get install -y build-essential pkg-config libssl-dev openssl python3 git curl
```

The Rust dependencies that link against OpenSSL need `libssl-dev` and `pkg-config`.

Install Rust:

```bash
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
. "$HOME/.cargo/env"
```

## macOS

Install the Command Line Tools and Rust:

```bash
xcode-select --install          # Command Line Tools: git, clang, make

curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
. "$HOME/.cargo/env"
```

### OpenSSL

macOS ships LibreSSL, but `dev up` needs OpenSSL 3. To install it with Homebrew:

```bash
brew install openssl@3
export PATH="$(brew --prefix openssl@3)/bin:$PATH"
openssl version
```

`openssl version` must report OpenSSL 3 or newer. Keep the `PATH` line in your shell configuration.

### Python

The `python3` in the Command Line Tools is older than 3.11, which the repository's test scripts need.
Install a current version:

```bash
brew install python
python3 -c 'import tomllib'          # no output means 3.11 or newer
```

If the check still fails, `/usr/bin/python3` comes first on your `PATH`. Put Homebrew's `bin`
directory before it, as `brew shellenv` does.

## SpacetimeDB 2.14.0

The SpacetimeDB installer is a version manager. It installs the latest `spacetime`, so you install
2.14.0 beside it and select it:

```bash
curl -sSf https://install.spacetimedb.com | sh -s -- -y
export PATH="$HOME/.local/bin:$PATH"        # add this to your shell profile too
spacetime version install 2.14.0
spacetime version use 2.14.0
spacetime --version                          # expect: spacetimedb tool version 2.14.0
```

The installer's old `--version` flag was removed upstream. Using it now fails with "unexpected
argument".

> **Warning:** Do not run `spacetime version upgrade`, even if `doctor` suggests it. It installs a
> newer version, and `dev up` accepts only 2.14.0. `doctor` does not report a newer version as wrong.

## What you do not need

- **A spacetimedb.com account.** The Native Host creates the Operator's identity at its first start
  and keeps the token in `.lyracore/native-owner-token`. It does not use a SpacetimeDB login that you
  already have.
- **A world database or extracted client data.** The Realm starts with an empty world, where you can
  log in with a Human Warrior. [Importing the world](./importing-the-world.md) is a later, optional
  step.
- **A game client on the same machine.** The client can run on
  [another machine on your network](./lan-play.md).

## Without the installer

Use the tag of the Release you want. For development, clone without `--branch` and follow
[Updating the checkout](./local-realm.md#updating-the-checkout).

```bash
git clone --branch v0.2.0 https://github.com/LyraCoreProject/LyraCore.git LyraCore
cd LyraCore
./lyracore doctor
```

`./lyracore` is a small shell script in the checkout. On its first run, it builds the CLI commit
pinned in `.lyracore-cli-rev` into `.lyracore/cli/<rev>/`, which takes a minute or two. Later runs
start the cached binary.

## `lyracore` and `./lyracore`

Which command to use depends on how you installed:

| Installation | What to use |
| --- | --- |
| `install.sh --source` | `lyracore` or `./lyracore`. With the launcher that the installer installs, they run the same thing. |
| Official Release | `./lyracore` for a checkout. `lyracore` belongs to the Release and does not run a checkout. |
| No installer | `./lyracore`, from the checkout root. CI uses this form. |

`install.sh --source` writes the `lyracore` launcher to `~/.local/bin`. The launcher looks upward from
your current directory for a checkout and runs that checkout's `./lyracore`:

- `lyracore` works from the checkout root and from any directory inside it.
- Each clone runs the CLI revision it pins, so several checkouts can sit side by side.
- Outside a checkout, it exits with status 2 and `not inside a LyraCore checkout`.

## CLI source and command reference

- The CLI's source is in
  [`LyraCoreProject/lyracore-cli`](https://github.com/LyraCoreProject/lyracore-cli).
- Its [`docs/commands.md`](https://github.com/LyraCoreProject/lyracore-cli/blob/main/docs/commands.md)
  lists every command and flag.
- [`agents/cross-repo-cli.md`](./agents/cross-repo-cli.md) gives the steps for a change that spans
  both repositories.
