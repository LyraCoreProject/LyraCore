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
2. The Realm is up: `lyracore status` in a project folder, `lyracore dev status` in a Source Checkout.
   The game ports answer only after the Realm has built its world. After a start, wait until the command
   says `Native Realm is ready`.
3. If the client runs on another machine, the Realm was started with `--lan`. Without it, both game
   ports listen on `127.0.0.1` only. See [Playing from another machine](./lan-play.md).
4. Port 3724 is open between the client and the Realm.
5. The client is build 5875.

## The client is not build 5875

The Realm refuses the login at once and answers that the game version is not valid. It reads the build
number in the client's first message and accepts only 5875.

The login screen shows the build number. Other 1.12.x builds and clients changed by a patch or a
launcher are not supported.

## The realm list appears, but selecting the realm hangs or drops

The client reached the logon port but not the world port. Open port 8085 between the two machines, not
only port 3724.

If you forward port 3724 to a Realm that was started without `--lan`, the realm list still advertises
`127.0.0.1`, and a client on another machine then dials itself. Stop the Realm, then start it with
`lyracore start --lan <this machine's private address>`, or `lyracore dev up --lan` and the address in
a Source Checkout. [Playing from another machine](./lan-play.md) has the steps.

## Login rejected, or wrong password

Run `lyracore account create <NAME>` again. For an existing account it sets a new password. The
name is uppercased and the password is at most 16 bytes.

After ten failed logins from one address in a minute, the Realm refuses that address until the minute
is over. Wait a minute, then try again.

`account create` needs a running Realm and the Operator credential that Realm was published
with.

## `lyracore start` fails with "spacetimedb-standalone extract-schema failed"

In a Source Checkout the message is `Local module schema inspection failed`.

Before `start` publishes the Module, a helper process compiles the Release's Module file to read its
tables. It never opens your Realm's data, so this failure does not mean that the Realm is damaged.

**Tell a crash from a bad Module.** In a Release, if the helper rejected the Module, the message gives an exit status,
and the helper's reason follows. If it crashed, the message names the signal, such as
`signal: 11 (SIGSEGV)`, and says `The schema helper crashed. This is not a mistake in the Realm's files.`
A Source Checkout's message gives neither. To run the helper by itself:

```bash
cd ~/.local/share/lyracore/releases/lyracore-<version>-linux-x86_64
libexec/spacetimedb-standalone extract-schema share/module.wasm --host-type wasm >/dev/null
echo $?
```

`0` means that it worked. A number above 128 means that a signal ended it: 139 is a segmentation
fault. Run it several times. If the same file sometimes works and sometimes crashes, suspect the
machine, not the Module.

**Look for hardware errors.** The helper loads every CPU core, so a faulty core can crash it:

```bash
journalctl -k -b | grep -iE 'mce|machine check|hardware error|segfault'
```

On one machine this showed machine-check errors from faulty cores. If the errors name a CPU, keep
the Realm off it. Here, cores 0 to 7 are the healthy ones:

```bash
lyracore stop
taskset -c 0-7 lyracore start
```

This got that machine's Realm running. It does not repair the CPU, and other programs can still fail
on the bad cores. A failed `lyracore start` stops the Host that it launched. A
failed `lyracore dev up` leaves it running: run `lyracore dev down`. If the Realm was already
running, stop it first, because a running Host keeps all its cores. Run `lyracore import` with the same `taskset` prefix. In a
[service](./quickstart-release.md#keep-the-realm-running), add `CPUAffinity=0-7` under `[Service]`.

If there are no hardware errors and it fails every time, install the Release again. Remove that
Release's folder first, because the installer does not overwrite it. Then run
`sh install.sh --version <version>` with the same version: a project folder runs only with the Release
that made it. If it still fails, [report it](../SUPPORT.md) with the full output.

## `lyracore start` or `dev up` says `is not authorized to perform action`

The credential in `.lyracore/` does not belong to the Realm's Operator. Commands that call the Realm,
such as `lyracore account create`, then end with:

```text
lyracore already has a different Operator identity. Keep the token file at <path>. Restore the original Operator credential from a backup before retrying. A newly issued token does not recover access to an existing Realm.
```

The first word is the name of the database. Restore the
`.lyracore/native-owner-token` and the `.lyracore/native-jwt/` folder that published this Realm. The
next start writes `.lyracore/native-cli.toml` again from the token.

Never delete `native-owner-token`. The Host then makes a token for a
new identity, which does not own your Realm. Deleting the file does not reset the Realm's ownership.
Without a copy of the old token you cannot start this Realm again: make a new one and import again.
Back up `native-owner-token` and `native-jwt/` together with the Realm's data.

## Still stuck

[`SUPPORT.md`](../SUPPORT.md) says where to ask. [triage.md](./triage.md) is the runbook an agent
follows to diagnose a local problem.
