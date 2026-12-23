# Running a local Realm

These are the everyday commands and the files to keep for a Realm in a Source Checkout. In the project folder of a Release, use `lyracore start`, `stop`,
`status` and `logs` instead of `dev up`, `dev down`, `dev status` and `dev logs`. A Release has no
`update`, `publish`, `doctor` or `dev smoke`. The files to keep and the Operator identity are the same.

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
from their spawn data. [What a restart ends](./native-operations.md#what-a-restart-ends) has the rules.

`dev down` saves every Character before it stops the Host. If the Host does not confirm that, or if it
crashed earlier, `dev down` says so and exits with `1`, and the `&&` above stops there. Read the log it
names, then run `lyracore dev up`. If it says that the Host still runs, run `dev down` again.

Exit codes: `0` is success, including "already up", "already down" after a clean stop and a `doctor`
with only warnings. `1` is an operational failure, such as a missing requirement or a failed
subprocess. `2` is a bad invocation, or a command run outside a checkout.

## Files to keep

`.lyracore/` is git-ignored. These hold the Realm's data and its ownership, so keep them together
across restarts:

| Path | Holds |
| --- | --- |
| `.lyracore/native-data/` | The Realm's data |
| `.lyracore/native-owner-token` | The Operator credential |
| `.lyracore/native-cli.toml` | The publisher configuration |
| `.lyracore/native-jwt/` | Local signing keys, reused after a restart |

Only your user can open `.lyracore/` (mode `0700`). `dev up` corrects an older folder and prints a
warning if it cannot. Do not share the folder: whoever has the token controls the Realm.

Back up `native-owner-token` and `native-jwt/` together with the data, and never delete the token. 0.1
cannot recover a Realm when every copy of its token is lost. If the token is gone, the Host
makes one for a new identity at its next start. That identity cannot publish to your Realm, so the
start fails with `is not authorized to perform action`.

If a signing key is damaged or the pair does not match, startup stops and does not replace it. A
certificate authority already in the Host's configuration takes precedence over these keys.

## What `dev up` does

It builds the pinned Native Host, runs preflight, publishes the Shard `lyracore`, claims the
Operator, installs the GUID range and sets the Realm address. All maps, Instances, Accounts and
Characters live in that one Shard.

`dev up` refuses to start when another process holds a port it needs. It does not read data from a
legacy multi-Shard Realm, and there is no migration for one:
[Migrating to the Native Host](./migrating-to-native-host.md) says what to do instead. `--single` is still accepted and has no effect.

## The Operator identity

Publishing and the CLI's requests must use the same identity. At its first start the Native Host makes
that identity, the Operator, and writes its token to `.lyracore/native-owner-token`. `dev up` uses the
token to publish, to claim the Operator and for every later request. It does not use a SpacetimeDB
login that you already have.

At each start `dev up` writes the publisher configuration to `.lyracore/native-cli.toml` from the
token. Both files have mode `0600`. A new identity cannot replace the existing publisher or Operator,
and deleting the files does not reset the Realm's ownership.

Only the Operator's token can create a database on this Host. The HTTP port refuses requests that a
browser marks as coming from a page on another site, and requests that are not addressed to `localhost`, a loopback address or its
own address.

To publish to a node on another HTTP port, keep that node's publisher configuration in
`.lyracore/native-cli.toml` and name the target:

```bash
lyracore publish --server http://127.0.0.1:13000
```

The target must be a numeric loopback address with a nonzero port. An SSH tunnel can connect that
address to a remote test Realm. `publish` does not start the Host or change its listener
addresses, and the Realm's advertised world address is provisioned separately. The next start of the
local Realm writes `native-cli.toml` again from this checkout's own token, so keep a copy of the other
node's file.

## Updating the checkout

```bash
lyracore update
```

1. It stops if the checkout has local edits to tracked files, and names them. Stash them first.
2. It fetches `origin`.
3. It stops if your branch has commits that `origin/main` does not have, or if an untracked file is
   where a new file must go. Other untracked files are left alone.
4. It moves the checkout to `origin/main` with `git reset --keep` and prints the old and the new
   commit.

`lyracore update --reset-mirror` replaces your commits with `origin/main`. It first saves them on a
branch named `lyracore-backup/<commit>`.

`update` does not restart anything. Run the restart it prints:

```bash
./lyracore dev down && ./lyracore dev up
```

That rebuilds the Native Host and republishes the Module. It does not delete Realm data.

When `.lyracore-cli-rev` changed in the update, the next `lyracore` command installs the new
pinned CLI on its own.

Without `lyracore update`:

```bash
git pull
./lyracore dev down && ./lyracore dev up
```

## Checking a Realm without a client

After you import content, create a player Account. Enter the same password at both prompts.

```bash
lyracore account create ALICE
lyracore dev smoke ALICE Ginger
```

The smoke test creates Ginger if needed, signs in, completes the encrypted world handshake,
reads the Character list and enters the world. It needs no GM access.

For a separate check that needs GM commands, run `lyracore character gm Ginger true`.
This grants access to the whole Account. Run `lyracore character gm Ginger false` to revoke it.
