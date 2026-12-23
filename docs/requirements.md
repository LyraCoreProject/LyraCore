# Requirements

`install.sh --source` checks that these tools are present, and that OpenSSL and SpacetimeDB have the
right version. It offers to install Rust, SpacetimeDB and `wasm-opt` for you.
Read this page when the installer or `lyracore doctor` reports something missing, or to set up by hand.

| Requirement | Version | Notes |
| --- | --- | --- |
| Rust | 1.97.1 | Installed through rustup. `rust-toolchain.toml` pins the version, and rustup fetches it with the `wasm32-unknown-unknown` target on the first `cargo` command in the checkout. Nothing lower builds. |
| SpacetimeDB CLI | exactly 2.14.0 | `module/Cargo.toml` pins `spacetimedb = "=2.14.0"`. |
| git, curl, a C toolchain | any current | For cloning, the SpacetimeDB installer and linking the Native Host. |
| python3 | 3.11 or newer | `dev up` runs `native-host/prepare-host.py` to build the Host. `lyracore import` also needs `python3`. Neither checks the version. The repository's own test scripts need 3.11. |
| openssl | OpenSSL 3 or newer | `dev up` creates its signing keys with this command. LibreSSL is refused. |
| wasm-opt | any current, optional | `spacetime publish` uses it to optimise the Module. Without it the publish succeeds and prints `Could not find wasm-opt to optimise the module`. The package is `binaryen` on Ubuntu, Debian and Homebrew. |

The Native Host builds with the same Rust 1.97.1, pinned in `native-host/rust-toolchain.toml`. If
rustup does not have it, `dev up` installs it. The first `dev up` also downloads SpacetimeDB's source
and the Rust crates, so it needs an internet connection.

## Ubuntu 24.04

```bash
sudo apt-get update
sudo apt-get install -y build-essential pkg-config libssl-dev openssl python3 git curl
```

`libssl-dev` and `pkg-config` are for the Rust dependencies that link against OpenSSL.

```bash
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
. "$HOME/.cargo/env"
```

## macOS

```bash
xcode-select --install          # Command Line Tools: git, clang, make

curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
. "$HOME/.cargo/env"
```

macOS ships LibreSSL, and `dev up` needs OpenSSL 3. With Homebrew:

```bash
brew install openssl@3
export PATH="$(brew --prefix openssl@3)/bin:$PATH"
openssl version
```

Keep that `PATH` line in your shell configuration. `openssl version` must report OpenSSL 3 or
newer.

The Command Line Tools `python3` is older than 3.11, which the repository's test scripts need. Install
a current one:

```bash
brew install python
python3 -c 'import tomllib'          # no output means 3.11 or newer
```

If that still fails, `/usr/bin/python3` comes first on `PATH`. Put Homebrew's `bin` directory
before it, as `brew shellenv` does.

## SpacetimeDB 2.14.0

The SpacetimeDB installer is a version manager. It installs the latest `spacetime`, and you pin
2.14.0 beside it:

```bash
curl -sSf https://install.spacetimedb.com | sh -s -- -y
export PATH="$HOME/.local/bin:$PATH"        # add this to your shell profile too
spacetime version install 2.14.0
spacetime version use 2.14.0
spacetime --version                          # expect: spacetimedb tool version 2.14.0
```

The installer's old `--version` flag was removed upstream and now fails with "unexpected
argument".

Do not run `spacetime version upgrade`, even if `doctor` suggests it. It installs a newer version, and
`dev up` accepts only 2.14.0. `doctor` does not report a newer version as wrong.

## What you do not need

- A spacetimedb.com account. The Native Host makes the Operator's identity at its first start and
  keeps the token in `.lyracore/native-owner-token`. It does not use a SpacetimeDB login that you
  already have.
- A world database or extracted client data. The Realm starts with an empty world, where you can log
  in with a Human Warrior. [Importing the world](./importing-the-world.md) is a later, optional step.
- A game client on the same machine. It can run on
  [another machine on your network](./lan-play.md).

## Without the installer

```bash
git clone https://github.com/LyraCoreProject/LyraCore.git LyraCore
cd LyraCore
./lyracore doctor
```

`./lyracore` is a small shell script in the checkout. On its first run it builds the CLI commit
pinned in `.lyracore-cli-rev` into `.lyracore/cli/<rev>/`, which takes a minute or two. Later runs
start the cached binary.

## `lyracore` and `./lyracore`

With the launcher that `install.sh --source` installs, they run the same thing. If you installed the
Official Release, `lyracore` belongs to that Release and does not run a checkout: use `./lyracore`
there. The `lyracore` launcher in `~/.local/bin` that `install.sh --source` writes looks upward from your current
directory for a checkout and runs that checkout's `./lyracore`.

- `lyracore` works from the checkout root and from any directory inside it.
- Each clone runs the CLI revision it pins, so several checkouts can sit side by side.
- Outside a checkout it exits with status 2 and `not inside a LyraCore checkout`.

Use `./lyracore` from the checkout root if you skipped the installer. CI uses that form.

The CLI's source is in
[`LyraCoreProject/lyracore-cli`](https://github.com/LyraCoreProject/lyracore-cli), and its
[`docs/commands.md`](https://github.com/LyraCoreProject/lyracore-cli/blob/main/docs/commands.md)
lists every command and flag. [`agents/cross-repo-cli.md`](./agents/cross-repo-cli.md) gives the
steps for a change that spans both repositories.
