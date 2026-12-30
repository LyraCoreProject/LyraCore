# Troubleshooting

This page lists the known failures of a local Realm, one section for each. For a problem on
Windows, read the [Windows guide](./windows.md) as well.

## The installer cannot list the Releases

`install.sh` says that GitHub could not list LyraCore Releases. If GitHub limits anonymous requests,
run `sh install.sh --release --version 0.1.1` to skip the Release lookup.

## `doctor` says a version is wrong

```text
  ✗ Rust             found 1.90.0, but this checkout needs 1.97.1 — `rustup update` ...
  ✗ SpacetimeDB      found 2.5.0, but 2.14.0 is required — upgrade with `spacetime version upgrade` ...
```

### Rust

Any `cargo` command in the checkout installs the pinned toolchain. This error therefore usually
means that your `rustc` does not come from rustup, for example because it comes from a distro
package or from Homebrew's `rust`.

To fix it, install rustup and put its shims first on `PATH`.

### SpacetimeDB

The repository needs exactly SpacetimeDB 2.14.0. SpacetimeDB versions install side by side, so
pinning this version removes nothing:

```bash
spacetime version install 2.14.0
spacetime version use 2.14.0
```

### WASM target

A missing WASM target is only a warning. To add it, run:

```bash
rustup target add wasm32-unknown-unknown
```

## The client says "Unable to connect"

Check these in order:

1. The `realmlist.wtf` that you edited is the file the client reads. Look in the client root and in
   `Data/<locale>/`.
2. The Realm is up. Run `lyracore status` in a project folder, or `lyracore dev status` in a Source
   Checkout. The game ports answer only after the Realm has built its world, so after a start, wait
   until the command that starts the Realm (`lyracore start` or `lyracore dev up`) says
   `Native Realm is ready`.
3. If the client runs on another machine, the Realm was started with `--lan` or `--vpn`. Without
   them, both game ports listen on `127.0.0.1` only. See [Playing from another machine](./lan-play.md).
4. Port 3724 is open between the client and the Realm.
5. The client is build 5875.

## The client is not build 5875

The Realm reads the build number in the client's first message and accepts only 5875. For any other
build, it refuses the login at once and answers that the game version is not valid.

The login screen shows the build number. Other 1.12.x builds are not supported, and neither are
clients changed by a patch or a launcher.

## The realm list appears, but selecting the realm hangs or drops

The client reached the logon port but not the world port. Open port 8085 between the two machines,
not only port 3724.

The same happens when the Realm was started without `--lan` or `--vpn`. Its realm list
advertises `127.0.0.1`, so a client on another machine dials itself. Stop the Realm, then start it with
the private address of the machine that runs it:

- In a project folder: `lyracore start --lan <this machine's private address>`
- In a Source Checkout: `lyracore dev up --lan <this machine's private address>`

[Over a VPN](./lan-play.md#play-over-a-vpn), the option can be `--vpn`.

Both machines must be on the same private network. Do not forward these ports on your router:
[a Realm on the internet is not safe](./lan-play.md#security).

[Playing from another machine](./lan-play.md) has the steps.

## Login rejected, or wrong password

Run `lyracore account password <NAME>` to set a new password. The name is uppercased, and the password
is at most 16 bytes.

`account create` and `account password` need a running Realm and the Operator credential that the
Realm was published with.

After ten failed logins from one address in a minute, the Realm refuses that address until the
minute is over. Wait a minute, then try again.

## `lyracore start` fails with "spacetimedb-standalone extract-schema failed"

In a Source Checkout, the message is `Local module schema inspection failed`.

Before `start` publishes the Module, a helper process compiles the Release's Module file to read its
tables. The helper never opens your Realm's data, so this failure does not mean that the Realm is
damaged.

### Tell a crash from a bad Module

In a Release, the message shows which of the two happened:

- **The helper rejected the Module.** The message gives an exit status, followed by the helper's
  reason.
- **The helper crashed.** The message names the signal, such as `signal: 11 (SIGSEGV)`, and says
  `The schema helper crashed. This is not a mistake in the Realm's files.`

A Source Checkout's message gives neither.

To run the helper by itself:

```bash
cd ~/.local/share/lyracore/releases/lyracore-<version>-linux-x86_64
libexec/spacetimedb-standalone extract-schema share/module.wasm --host-type wasm >/dev/null
echo $?
```

An exit status of `0` means that it worked. A number above 128 means that a signal ended the helper:
139 is a segmentation fault.

Run the command several times. If the same file sometimes works and sometimes crashes, suspect the
machine, not the Module.

### Look for hardware errors

The helper loads every CPU core, so a faulty core can crash it. Search the kernel log:

```bash
journalctl -k -b | grep -iE 'mce|machine check|hardware error|segfault'
```

On one machine, this showed machine-check errors from faulty cores.

If the errors name a CPU, keep the Realm off it. On that machine, cores 0 to 7 were the healthy
ones:

```bash
lyracore stop
taskset -c 0-7 lyracore start
```

This got that machine's Realm running. It does not repair the CPU, and other programs can still fail
on the bad cores.

When you apply this workaround:

- Make sure the Host is stopped before you start it with `taskset`, because a running Host keeps all
  its cores. If the Realm was already running, stop it first.
- A failed `lyracore start` stops the Host that it launched. A failed `lyracore dev up` leaves the
  Host running, so run `lyracore dev down`.
- Run `lyracore import` with the same `taskset` prefix.
- In a [service](./quickstart-release.md#keep-the-realm-running), add `CPUAffinity=0-7` under
  `[Service]`.

### No hardware errors

If there are no hardware errors and the helper fails every time, install the Release again:

1. Remove that Release's folder, because the installer does not overwrite it.
2. Run `sh install.sh --version <version>` with the same version, because a project folder runs only
   with the Release that made it.

If it still fails, [report it](../SUPPORT.md) with the full output.

## `lyracore start` or `dev up` says `is not authorized to perform action`

The credential in `.lyracore/` does not belong to the Realm's Operator. Commands that call the
Realm, such as `lyracore account create`, then end with:

```text
lyracore already has a different Operator identity. Keep the token file at <path>. Restore the original Operator credential from a backup before retrying. A newly issued token does not recover access to an existing Realm.
```

The first word of this message is the name of the database.

To fix it, restore the `.lyracore/native-owner-token` file and the `.lyracore/native-jwt/` folder
that published this Realm. The next start writes `.lyracore/native-cli.toml` again from the token.

**Never delete `native-owner-token`.** Deleting the file does not reset the Realm's ownership.
Instead, the Host makes a token for a new identity, which does not own your Realm. Without a copy of
the old token, you cannot start this Realm again: you have to make a new Realm and import again.

Back up `native-owner-token` and `native-jwt/` together with the Realm's data.

## A command says `Only the Operator may use this port`

Some `spacetime` commands, such as `sql` and `call`, print only `HTTP status client error (403 Forbidden)`.

The HTTP port answers only requests with the Operator's token. The `spacetime` command sends the token of
its own login unless you name the Realm's configuration:

```bash
spacetime --config-path .lyracore/native-cli.toml sql -s http://127.0.0.1:3000 lyracore "SELECT id FROM game_account"
```

A program of your own must send the token from `.lyracore/native-owner-token` in the header
`Authorization: Bearer <token>`. Whoever has the token controls the Realm, so do not share it.

## Patrols and wandering creatures stand still

On 0.1.0, this can happen after 10 January 2027, 14:28 UTC. A clock counter in the server then starts
again from zero, and the server can think that a creature is still on its last walk. Restart the Realm
once after that time:

```bash
lyracore stop
lyracore start
```

If a service runs the Realm, run `systemctl --user restart lyracore` instead. Characters and the imported
world stay. [Update to 0.1.1](./updating.md#from-010-to-011) to prevent this.

If you see this on 0.1.1 or later, restart the Realm too, and [report it](../SUPPORT.md).

## The Realm stalls for a moment at each snapshot

Check whether the machine has moved Native Host memory to swap. Free enough RAM to keep the
Host in memory. A full world needs about 3 GB for the Host.

## Still stuck

[`SUPPORT.md`](../SUPPORT.md) says where to ask, and has a sentence that you can
[give to your coding agent](../SUPPORT.md#let-your-coding-agent-look-into-it). The agent then looks for the
cause on your machine and drafts a report.
