# Running a local Realm

## Everyday commands

```bash
lyracore dev status                  # what is running, and whether the database is published
lyracore dev logs                    # the Native Host log
lyracore dev down                    # stop what this CLI started
lyracore dev down && lyracore dev up # restart: rebuild and republish, nothing is wiped
lyracore config                      # show the remembered client-data path
lyracore character gm NAME true      # GM commands for that character's Account; false revokes
lyracore update                      # move the checkout to the latest LyraCore
```

Exit codes: `0` is success, including "already up", "already down" and a `doctor` with only
warnings. `1` is an operational failure, such as a missing requirement or a failed subprocess. `2`
is a bad invocation, or a command run outside a checkout.

## Files to keep

`.lyracore/` is git-ignored. These hold the Realm's data and its ownership, so keep them together
across restarts:

| Path | Holds |
| --- | --- |
| `.lyracore/native-data/` | The Realm's data |
| `.lyracore/native-owner-token` | The Operator credential |
| `.lyracore/native-cli.toml` | The publisher configuration |
| `.lyracore/native-jwt/` | Local signing keys, reused after a restart |

If a signing key is damaged or the pair does not match, startup stops and does not replace it. A
certificate authority already in the Host's configuration takes precedence over these keys.

## What `dev up` does

It builds the pinned Native Host, runs preflight, publishes the Shard `lyracore`, claims the
Operator, installs the GUID range and sets the Realm address. All maps, Instances, Accounts and
Characters live in that one Shard.

`dev up` refuses to start when another process holds a port it needs. It does not merge data from
a legacy multi-Shard Realm: [Migrating to the Native Host](./migrating-to-native-host.md) gives
those steps. `--single` is still accepted and has no effect.

## The Operator identity

Publishing and the CLI's requests must use the same identity. `dev up` takes the first of these
that exists:

1. the credential in `.lyracore/native-owner-token`;
2. an existing SpacetimeDB login;
3. a new identity created by the local node.

It saves the credential in `.lyracore/native-owner-token` and the publisher configuration in
`.lyracore/native-cli.toml`, both with mode `0600`. A new identity cannot replace the existing
publisher or Operator, and deleting the files does not reset the Realm's ownership.

To publish to a node on another HTTP port, keep that node's publisher configuration in
`.lyracore/native-cli.toml` and name the target:

```bash
lyracore publish --server http://127.0.0.1:13000
```

The target must be a numeric loopback address with a nonzero port. An SSH tunnel can connect that
address to a remote test Realm. `publish` does not start the Host or change its listener
addresses, and the Realm's advertised world address is provisioned separately.

## Updating the checkout

```bash
lyracore update
```

1. It fetches `origin`.
2. It stops if the checkout has local edits to tracked files, and names them. Commit or stash
   them first, because the next step is `git reset --hard origin/main`. Untracked files are left
   alone.
3. It resets to `origin/main` and prints the old and the new commit.

It does not restart anything. Run the restart it prints:

```bash
lyracore dev down && lyracore dev up
```

That rebuilds the Native Host and republishes the Module. It does not delete Realm data.

When `.lyracore-cli-rev` changed in the update, the next `lyracore` command installs the new
pinned CLI on its own.

Without the CLI:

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
