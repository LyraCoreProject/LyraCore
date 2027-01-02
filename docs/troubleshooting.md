# Troubleshooting

This page lists the known failures of a local Realm, one section for each. For a problem on
Windows, read the [Windows guide](./windows.md) as well.

## The installer cannot list the Releases

`install.sh` says that GitHub could not list LyraCore Releases. If GitHub limits anonymous requests,
run `sh install.sh --release --version 0.2.0` to skip the Release lookup.

## `doctor` says a version is wrong

```text
  ✗ Rust             found 1.90.0, but this checkout needs 1.97.1 — `rustup update` ...
  ✗ SpacetimeDB      found 2.5.0, but 2.14.0 is required — run `spacetime version install 2.14.0 && ...`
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

## `lyracore start` fails when the Host loads the rules

The rules of a Realm are a library that the Native Host loads. In a Release, that is the file
`share/rules.so`. The message shows what happened:

- **`LyraCore <version> is damaged`.** The library is missing, or it is not the file that this Release was
  built with. The command started and changed nothing. [Install the Release
  again](#install-the-release-again).
- **`does not take these rules, and it keeps its old ones`.** The Host read the library and refused it. The
  rest of the message is the reason. The Realm keeps its data and its old rules.
- **`still has the rules of LyraCore 0.1`.** 0.1 made this Realm, and 0.2 does not open it yet. The data does not
  change. [From 0.1 to 0.2](./updating.md#from-01-to-02) says how to move it.
- **`exited during startup`, or the command waits for minutes and then fails.** The Host ended.
  `lyracore logs` shows its log. After a crash the Host starts itself again, and the log has a line such as
  `Native watchdog: Host 1234 exited (signal: 11 (SIGSEGV)), restart in 1s`. After eight crashes the Realm
  stays down. [Find the first error](./quickstart-release.md#crashes) before you start it again.
  If it sometimes works and sometimes crashes, suspect the machine.

### Look for hardware errors

The Host uses every CPU core, so a faulty core can crash it. Search the kernel log:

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
- Run `lyracore import` with the same `taskset` prefix.
- In a [service](./quickstart-release.md#keep-the-realm-running), add `CPUAffinity=0-7` under
  `[Service]`.

### Install the Release again

Do this for a damaged Release, or if the Host crashes every time and there are no hardware errors:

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

**Never delete `native-owner-token`.** Deleting the file does not reset the Realm's ownership. While
`native-cli.toml` still has the token, `start` refuses and prints the command that writes the file again.
Without both files, the Host makes a token for a new identity, which does not own your Realm. Without a
copy of the old token, you cannot start this Realm again: you have to make a new Realm and import again.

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

## A Shard stays closed because of a damaged save

The game ports refuse every player, and `lyracore logs` has a line like this:

```text
the first save in the log file 00000000000000000021.stdb.log is damaged, and it was perhaps complete: a complete save follows it
```

The Realm could open without this save, but then it could lose changes that it had saved. So it stays closed and
changes no file of the log. Each start gives the same error.

1. Stop the Realm with `lyracore stop`, or with `systemctl --user stop lyracore` for a service.
2. Copy `.lyracore/native-data` to another place. Delete no file in it.
3. [Restore a backup](./quickstart-release.md#restore-a-backup).
4. [Report it](#still-stuck) with the line from the log. Keep the copy, because it can still hold the lost changes.

## The Realm stalls for a moment at each snapshot

Check whether the machine has moved Native Host memory to swap. Free enough RAM to keep the
Host in memory. A full world needs about 3 GB for the Host.

## Still stuck

[`SUPPORT.md`](../SUPPORT.md) says where to ask, and has a sentence that you can
[give to your coding agent](../SUPPORT.md#let-your-coding-agent-look-into-it). The agent then looks for the
cause on your machine and drafts a report.
