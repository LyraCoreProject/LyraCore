# Troubleshooting

One entry for each known failure of a local Realm. For a problem on Windows, read
the [Windows guide](./windows.md) as well.

## `doctor` says a version is wrong

```text
  ✗ Rust             found 1.90.0, but this checkout needs 1.97.1 — `rustup update` ...
  ✗ SpacetimeDB      found 2.5.0, but 2.14.0 is required — upgrade with `spacetime version upgrade` ...
```

**Rust.** Any `cargo` command in the checkout installs the pinned toolchain, so this error
usually means your `rustc` does not come from rustup. A distro package or Homebrew's `rust` does
this. Install rustup and put its shims first on `PATH`.

**SpacetimeDB.** The repository needs exactly 2.14.0. Versions install side by side, so pinning
it removes nothing:

```bash
spacetime version install 2.14.0
spacetime version use 2.14.0
```

**WASM target.** This one is a warning: `rustup target add wasm32-unknown-unknown`.

## The client says "Unable to connect"

Check these in order:

1. `realmlist.wtf` is the file the client reads. Look in the client root and in `Data/<locale>/`.
2. The Realm is up: `lyracore dev status`.
3. Port 3724 is open between the client and the Realm.
4. The client is build 5875.

## The client is not build 5875

The client rejects the logon challenge or disconnects partway through the handshake. There is no
version error, because the logon server speaks only the 1.12.1 build 5875 messages and another
build's messages do not decode.

The login screen shows the build number. Other 1.12.x builds and clients changed by a patch or a
launcher are not supported.

## The realm list appears, but selecting the realm hangs or drops

The realm list gave the client a world address it cannot reach. A Realm started without `--lan`
advertises `127.0.0.1`, and a client on another machine then dials itself.

Start the Realm with `lyracore dev up --lan <this machine's private address>` and open port 8085
between the two machines. [Playing from another machine](./lan-play.md) has the steps.

## Login rejected, or wrong password

Run `lyracore account create <NAME>` again. For an existing account it sets a new password. The
name is uppercased and the password is at most 16 bytes.

The fixture's `TEST` account has no usable password until you set one this way.

`account create` needs a running Realm and the Operator credential that Realm was published
with.

## `dev up` says `operator already claimed`

The credential in `.lyracore/` does not match the Shard's Operator. Restore the
`.lyracore/native-owner-token` and `.lyracore/native-cli.toml` that published this Realm.
Deleting them does not reset the Realm's ownership.

## Still stuck

[`SUPPORT.md`](../SUPPORT.md) says where to ask. [triage.md](./triage.md) is the runbook an agent
follows to diagnose a local problem.
