# Migrating to the Native Host

The Gateway is gone. The Native Host accepts WoW connections, and the Module handles every request,
Relay and Refusal. [The architecture](./architecture.md#native-host-migration)
describes the new runtime. This page tells you what to change in your checkout, branch or Package.

| You have | Read |
| --- | --- |
| A local development Realm | [Local Realm](#local-realm) |
| A branch or fork that changes `gateway/` | [Branches that change the Gateway](#branches-that-change-the-gateway) |
| A Package | [Package changes](#package-changes) |
| A multi-Shard Realm with players | [Multi-Shard Realms](#multi-shard-realms) |

## Local Realm

The new runtime does not read data from the old one. Your local Accounts and Characters stay in the
old SpacetimeDB data and do not come across. Plan to import content and create Accounts and
Characters again.

1. Keep the old data intact. Use a [0.1 Source Checkout](./quickstart-source.md) for the new
   Realm. `./lyracore` installs the pinned CLI on its next run.
2. In the old checkout, stop the runtime with `./lyracore dev down`. Native startup refuses a
   running legacy Realm or an unrelated process on port 3000, 3724 or 8085.
3. In the new checkout, check the [requirements](./requirements.md) with `./lyracore doctor`.
   Both the Module and the Native Host use Rust 1.97.1. Install it with
   `rustup toolchain install 1.97.1`. Check for SpacetimeDB CLI 2.14.0 and OpenSSL 3 or newer.
4. Run `./lyracore dev up`. The first run also builds the Native Host.
5. [Import the world](./importing-the-world.md) with `./lyracore import`, then run
   `./lyracore account create ALICE`.

To [check login and world entry](./local-realm.md#checking-a-realm-without-a-client), run
`./lyracore dev smoke ALICE Ginger` with the Account password. The check creates Ginger if needed.

Keep the [Realm data, Operator identity and signing keys](./local-realm.md#files-to-keep) together.
`.lyracore/native-owner-token` and `.lyracore/native-cli.toml` replace `.lyracore/coordinator-token`.
The Host builds in `.lyracore/native-host/` and logs to `.lyracore/logs/spacetime.log`.
`dev up` publishes a single Shard, `lyracore`. For [development reload](./development-reload.md),
stop the Host with `./lyracore dev down` before starting `./lyracore dev watch`.

## Branches that change the Gateway

A default rebase can move Gateway changes into the Module or protocol crate where they do not
build. [Port a branch](#port-a-branch) turns off rename detection so you can port the changes by
hand. Do not restore the deleted files.

### Where the code went

| Old location | New location |
| --- | --- |
| `gateway/src/codec/*` | `crates/lyracore-protocol/src/codec/*`, mostly unchanged |
| `gateway/src/world/who.rs` | `module/src/native/who.rs` |
| `packet_lint.rs` | deleted; nothing called it |
| `gateway/examples/*` | `crates/lyracore-protocol/examples/*` |
| `gateway/src/world/entry.rs` | `login` and `enter` in `module/src/native/world.rs` |
| `gateway/src/world/handlers/<area>.rs` | `module/src/native/<area>.rs`, with the renames below |
| `gateway/src/world/{party,mail,loot,social,chat_flood}.rs` | `module/src/native/` file of the same name |
| `gateway/src/world/party_mirror.rs` | `module/src/native/party.rs` and `module/src/group/mirror.rs` |
| `gateway/src/world/{whisper,presence}.rs` | `module/src/native/chat.rs` and `social.rs` |
| Opcode routing in `gateway/src/world/routing.rs`, `family.rs` | `receive` in `module/src/native/world.rs` |
| `gateway/src/logon/*`, World Session and Login Queue code | `module/src/native/logon.rs`, `admission.rs`, `mod.rs` |
| Movement handler, `coalesce.rs`, `stdb/movement_batch.rs` | `native/world.rs` calls `crate::world::apply_movement_update`; the Host's output queue supersedes queued Coalescible Motion (`native-host/src/feed.rs`) |
| `gateway/src/stdb/{store,reads}/*`, `relays.rs`, `subscriptions.rs` | Gone. Read tables through `ctx.db` |
| `gateway/src/codec/*/subscriptions.rs`, Relay fanout | The Module code that raises the Relay calls `crate::native::<relay>` |
| `gateway/src/stdb/aoi.rs`, `world_view/*` | `module/src/aoi.rs` and `module/src/native/visibility.rs` |
| `gateway/src/{main,accept,config,read_deadline,fd_limit}.rs`, `gateway/src/world/{transport,egress}.rs` | The Host extension in `native-host/src/` |
| Other `gateway/src/stdb/*` read and call wrappers | Gone. Read tables through `ctx.db` and call core functions directly |
| `load_sample.rs`, `stage_timing.rs`, `movement_batch_metrics.rs`, `provision_cli.rs` | Gone |
| Gateway Shard routing and Transfer coordination | Gone. See [Character transfer](./character-transfer.md) |
| `gateway/src/world/*_tests.rs`, `test_support/world_fake` | Module unit tests, `module/tests/*` and `native-host/check.py` |
| `gateway/tests/*` | The `admission-wait` and `recovery` checks in `native-host/check.py`, and durable tests |

These handlers have new names. `char.rs` is `character.rs`, `gameobject.rs` is `object.rs`, `item.rs` is
`inventory.rs` and `weather.rs` is `environment.rs`. Vendor and bank requests are in `economy.rs`.
Melee is in `combat.rs`. Casts are in `cast.rs`.

For the dispatch order, see [Add an opcode](./recipes/add-an-opcode.md#4-dispatch-and-deliver).
Check the raw opcode routes at the start of `receive` in `module/src/native/world.rs` before
searching for the `ClientOpcodeMessage` variant. These routes include movement, teleport
acknowledgements, auction browsing, reputation and addon chat. After handling teleport
acknowledgements, a pending `WorldPort` drops all requests except `CMSG_PING`, `CMSG_PLAYER_LOGOUT`
and `CMSG_LOGOUT_CANCEL`. A same-map teleport drops only movement. Check `native/unavailable.rs`
for requests the Realm ignores or answers as unavailable.

### Patterns

**Client request.** The Gateway decoded a packet, checked it and called a `gw_*` reducer through
`call_reducer!`. Now `receive` in `native/world.rs` routes the request to the handler for its area.
The handler runs inside the transaction. It applies the Gate, calls the core function directly and
sends replies with `super::send(ctx, connection_id, message, false)`. In `module/src/native/death.rs`,
`CMSG_SPIRIT_HEALER_ACTIVATE` applies a Gate and calls the core function. `confirm_spirit_healer`
in the same file sends a reply. `native/gossip.rs` calls it.

**Refusal.** A request handler returns `Result<(), Rollback>`. `Rollback::Refusal` rolls back the
transaction, and the Native Host then sends its reply packets. The list of packets can be empty.
`Rollback::Failure` ends the World Session with a Transport Loss. A plain `String` error converts to
`Failure`. A core operation that refuses returns a typed Refusal: the family's enum when the
client reply depends on the reason, or `crate::Refusal` when it does not. The `?` operator
converts `crate::Refusal` to a silent `Rollback::Refusal`. The handler maps a family enum
to its reply packets with an exhaustive `match`, as `native/social.rs` does. Only
`native_world_receive` writes the `native_reply:` envelope.

Do not send a packet with `send` and then return `Err`, because the rollback deletes the packet.

**Relay.** The Gateway subscribed to a Relay table and encoded each new row. Now the Module code that
raises the Relay calls the native Relay function in the same transaction. `module/src/breath_relay.rs`
passes the value to `crate::native::environment::breath_event` and writes no row. Write a Relay
row only when something reads it after the transaction. Put a new Relay function in its family's
file under `module/src/native/` and call it by that path. The function selects the recipient and builds the packet with the protocol crate. For one
Character, use `send_to_character` or `send_raw_to_character` in `native/mod.rs`. For nearby
observers, use `visibility::broadcast`.

**Gateway Verb.** Durable tests and `native-host/check.py` call the remaining `gw_*` reducers
in `module/src/gw.rs` as the Operator. The native runtime does not call them. If your
branch adds a `gw_*` reducer only so the Gateway can call it, put that logic in the native handler
instead. A change to a `gw_*` argument list is a schema change. `dev watch` refuses it.

**Packet codec.** Codec changes move across with small edits. The protocol crate builds for WASM,
so it cannot use threads, sockets or the system clock.

### Port a branch

Commit or stash your work first, then run `git fetch origin main`.
The rebase removes Gateway changes from your commits, so save them before you start.

1. Make a backup branch: `git branch backup/my-branch HEAD`.
2. Run `git merge-base HEAD origin/main`. If it prints a commit, go to step 3. If it prints nothing,
   your branch is older than 24 December 2026. On that day the history was rewritten: every commit
   got a new ID, and the files stayed the same. In Bash, print the newest `main` commit in your
   branch and the commit with the same files in the new history:

   ```bash
   awk 'NR==FNR{new[$1]=$2;next} $1 in new{print $2, new[$1]; exit}' \
     <(git log --format='%T %H' origin/main) <(git log --format='%T %H' HEAD)
   ```

   Move your commits to the new history with `git rebase --onto <second ID> <first ID>`. Then
   `git merge-base HEAD origin/main` prints the second ID.
3. Save the Gateway diff outside the repository. Choose an unused filename and check that the
   saved diff contains your changes before continuing.
   `git diff $(git merge-base HEAD origin/main) HEAD -- gateway/ > "$HOME/my-branch-gateway.diff"`.
4. Run `git rebase -X no-renames origin/main`. At each stop, run
   `git rm -r -f -q --ignore-unmatch gateway/`, resolve the other conflicts as usual, then run
   `git rebase --continue`. Git drops a commit that changed
   only `gateway/`. If it stops on an empty commit, run `git rebase --skip`.
5. After the rebase, `git ls-files gateway/` must print nothing. Check that
   `git diff --stat origin/main HEAD` lists only your changes.
6. For each hunk in the saved diff, find the new location in the table. Read the new code, then make
   the same change in a new commit.
7. Move Gateway tests to the matching Module tests. If a test checks wire bytes or packet order,
   add a check to `native-host/check.py` as [testing.md](./testing.md#native-protocol-tier) describes.
8. Run the checks in [testing.md](./testing.md), including the native protocol check.

The runtime change already includes some fixes. Before you port a change, read the new handler.
For example, the native Module already asks a Spirit Healer to confirm before it resurrects a ghost.

If you already merged the target branch into your branch, the merge dropped your Gateway changes, and
step 3 saves an empty diff. Save the changes from your own commits instead:
`git log --full-history --no-merges -p origin/main..HEAD -- gateway/ > "$HOME/my-branch-gateway.diff"`.
The rebase in step 4 replays those commits, so the steps still apply. If step 2 printed two IDs, save
the changes before you move your commits, with the first ID in place of `origin/main`.

## Package changes

The Gateway removal kept the following Package signatures but changed their behaviour. The
Package API lint does not report these changes. [package-api.md](./package-api.md) gives the full contract.

- `emit_bot_invite_intent` and `emit_bot_leave_intent` change the group in the same transaction.
  They create no Group Intent. A group invariant failure aborts the transaction.
- Core checks Sessionless Action Consent before invite, leave and automatic acceptance. Suppressed
  consent leaves an incoming invitation unanswered. Absent consent permits sessionless actions.
- `set_sessionless_action_consent` also clears the Character's last completed Character Relocation.
- `enter_sessionless_areatrigger` moves the Character in the same transaction. Its `u64` result was
  a Transfer Intent id and is now the id of the completed Character Relocation. A Package that looks
  up a Transfer Intent with that id still compiles and finds nothing. A repeat call with the same
  AreaTrigger, destination and controller generation returns the same id while the Character stays
  in that partition. Only the latest relocation remains.
- `party_facts` reads the durable party roster. Live Units supply the current map and Instance. For
  an absent Unit, the partition can come only from legacy coordination records.

If your Package waits for a Group Intent or Transfer Intent to complete, remove that wait. The
action is complete when the call returns.

## Multi-Shard Realms

Do not update a Realm that has players. This change has no migration for durable state from
several Shards, pending Escrows and Holds, Gateway leases or Account Claims. When old leases and
Account Claims expire, the Module despawns their Characters and can remove channel memberships. A
separate reviewed migration must come first. Keep the old deployment intact. Commit `1fb94a38` was
the last `main` commit before the Native Host.
