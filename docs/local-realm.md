# Running a local Realm

This page covers the everyday commands for a Realm in a Source Checkout and the files you need to keep.

In the project folder of a Release, use `lyracore start`, `stop`, `status` and `logs` instead of
`dev up`, `dev down`, `dev status` and `dev logs`. A Release has no `publish`, `doctor` or `dev smoke`,
and its `update` [moves the Realm](./quickstart-release.md#update-the-realm). The files to keep and the
Operator identity are the same.

## Everyday commands

```bash
lyracore dev status                  # what is running, and whether the database is published
lyracore dev logs                    # the Native Host log
lyracore dev down                    # stop what this CLI started
lyracore dev down && lyracore dev up # restart: rebuild and republish
lyracore config                      # show the remembered client-data path
lyracore character gm NAME true      # GM commands for that character's Account; false revokes
lyracore update                      # move the checkout to the latest LyraCore
```

A restart keeps Accounts, Characters, what they own and the imported content. Creatures start again
from their spawn data. For the rules, see
[What a restart ends](./native-operations.md#what-a-restart-ends).

### Stopping the Realm

`dev down` saves every Character before it stops the Host. If the Host does not confirm the save, or
if the Host crashed earlier, `dev down` says so and exits with `1`. In that case, the restart command
above stops at the `&&`:

1. Read the log that `dev down` names.
2. Run `lyracore dev up`.

If `dev down` says that the Host still runs, run `dev down` again.

### Exit codes

| Code | Meaning |
| --- | --- |
| `0` | Success. This includes "already up", "already down" after a clean stop, and a `doctor` run with only warnings. |
| `1` | Operational failure, such as a missing requirement or a failed subprocess. |
| `2` | Bad invocation, or a command run outside a checkout. |

## Files to keep

`.lyracore/` is git-ignored. The following paths hold the Realm's data and its ownership, so keep
them together across restarts:

| Path | Holds |
| --- | --- |
| `.lyracore/native-data/` | The Realm's data |
| `.lyracore/native-owner-token` | The Operator credential |
| `.lyracore/native-cli.toml` | The publisher configuration |
| `.lyracore/native-jwt/` | Local signing keys, reused after a restart |
| `.lyracore/rules/` | The library with the game rules that the Realm runs, and the one before it |

Only your user can open `.lyracore/` (mode `0700`). `dev up` corrects the mode of an older folder,
and prints a warning if it cannot. Do not share the folder: whoever has the token controls the Realm.

### Backups

Back up `native-owner-token` and `native-jwt/` together with the data, and never delete the token.

LyraCore cannot recover a Realm when every copy of its token is lost. If only `native-owner-token` is gone,
the next start refuses and prints the command that writes it again from `native-cli.toml`. If both files are
gone, the Host makes a token for a new identity at its next start. That identity cannot publish to your
Realm, so the start fails with `is not authorized to perform action`.

### Signing keys

If a signing key is damaged or the key pair does not match, startup stops and does not replace the
key. A certificate authority already in the Host's configuration takes precedence over these keys.

## What `dev up` does

`dev up`:

1. Builds the pinned Native Host.
2. Runs preflight.
3. Publishes the Shard `lyracore`.
4. Claims the Operator.
5. Installs the GUID range.
6. Sets the Realm address.

All maps, Instances, Accounts and Characters live in that one Shard.

`dev up` refuses to start when another process holds a port it needs.

It does not read data from a legacy multi-Shard Realm, and there is no migration for one. See
[Migrating to the Native Host](./migrating-to-native-host.md) for what to do instead. `--single` is
still accepted and has no effect.

## The Operator identity

Publishing and the CLI's requests must use the same identity. This identity is the Operator. The
Native Host makes it at its first start and writes its token to `.lyracore/native-owner-token`.

`dev up` uses the token to publish, to claim the Operator and for every later request. It does not
use a SpacetimeDB login that you already have.

At each start, `dev up` writes the publisher configuration to `.lyracore/native-cli.toml` from the
token. Both files have mode `0600`. A new identity cannot replace the existing publisher or Operator,
and deleting the files does not reset the Realm's ownership.

### Access to the Host

The HTTP port refuses:

- requests without the Operator's token, except `/v1/ping`, a lookup of the Shard's name or
  identity, and a Peer Call with a token that this Host signed
- requests that a browser marks as coming from a page on another site
- requests that are not addressed to `localhost`, a loopback address or the Host's own address

`./lyracore` sends the token itself. For the `spacetime` command, pass
`--config-path .lyracore/native-cli.toml` and the Host's address with `-s http://127.0.0.1:3000`; its own
login gets [a refusal](./troubleshooting.md#a-command-says-only-the-operator-may-use-this-port).

### Publishing to another port

To publish to a Host on another HTTP port of this machine, name the target:

```bash
lyracore publish --server http://127.0.0.1:13000
```

- The target must be a numeric loopback address with a nonzero port.
- Both files of this checkout, `.lyracore/native-owner-token` and `.lyracore/native-cli.toml`, must hold the
  token of that Host's Operator.
- The Host loads the rules from its own disk, and the publish sends only their SHA-256. Start that Host
  with `LYRACORE_RULES_DIR` set to the absolute path of this checkout's `.lyracore/rules`.
- For a remote test Realm, an SSH tunnel to its HTTP port is not enough. First copy
  `.lyracore/rules/<SHA-256>` into the rules folder of that Host. The folder must belong to the Host's user
  and have mode `0700`.
- `publish` does not start the Host or change its listener addresses. The Realm's advertised world
  address is provisioned separately.
- Keep a copy of this checkout's own two token files. The local Realm belongs to that token.

## Updating the checkout

```bash
lyracore update
```

The command does the following:

1. Stops if the checkout has local edits to tracked files, and names them. Stash them first.
2. Finds the latest published Release on GitHub and fetches its tag from origin. It uses
   prereleases while there is no full Release. Add `--prerelease` to include them after that.
   If no Release has been published, the command stops.
3. Stops if you are on a branch you made, if the checkout has commits the Release does not have,
   or if an untracked or ignored file is where a new file must go. Other untracked files are left
   alone. A checkout of `main` that an older installer made can still update.
4. Moves the checkout to the Release tag in detached HEAD and prints the old and new versions
   and commits.

To replace rewritten mirror history, run `lyracore update --reset-mirror` from an origin Release
tag or from the tracked `origin/main` commit. It first saves the current commit on a branch named
`lyracore-backup/<commit>`. It still refuses local commits and branches you made.

**A Realm that this checkout made with 0.1 does not open in 0.2.** Read [A Realm in a Source
Checkout](./updating.md#a-realm-in-a-source-checkout) before you update from a 0.1 tag.

`update` does not restart anything. Run the restart command that it prints:

```bash
./lyracore dev down && ./lyracore dev up
```

The restart rebuilds the Native Host and republishes the Module. It does not delete Realm data.

If the update changed `.lyracore-cli-rev`, the next `lyracore` command installs the new pinned CLI on
its own.

To update without `lyracore update`:

```bash
tag=v0.2.0 # replace with the published Release tag you want
git fetch origin tag "$tag"
git checkout --no-overwrite-ignore --detach "refs/tags/$tag"
./lyracore dev down && ./lyracore dev up
```

For development on `main`, use `git fetch origin main` and
`git switch -c development --track origin/main`. Update that branch with Git.

## Checking a Realm without a client

After you import content, create a player Account and run the smoke test. Each command asks for the
password once. Enter the same password both times.

```bash
lyracore account create ALICE
lyracore dev smoke ALICE Ginger
```

The smoke test:

- Creates the Character Ginger if needed.
- Signs in.
- Completes the encrypted world handshake.
- Reads the Character list.
- Enters the world.

It needs no GM access.

For a separate check that needs GM commands, run `lyracore character gm Ginger true`. This grants GM
access to the whole Account. To revoke it, run `lyracore character gm Ginger false`.
