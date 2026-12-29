# Peer Calls between native Shards

Outboxes must be saved tables. Rules may only insert into them. The Host
records each outbox row through `InstanceEnv::insert` and assigns its
stream sequence in the same transaction. The sender rechecks committed state
after each wakeup and waits for durability before dispatch. Each outbox has
one ordered stream per target. Different streams can make progress independently.

The receiver commits a successful outcome with the rule. After a Refusal
it rolls back the rule and records the Refusal separately. A duplicate
delivery gets the stored outcome. The sender saves the reply
before running `on_result`. A successful callback commits its changes, deletes
the message and advances the acknowledgment together. A native callback rollback
leaves the reply pending for the IDC actor to retry, including after a restart.
A persistent failure holds up that stream until the rule is repaired. If the
writer fails after commit, its replacement resumes at the next sequence.
WASM senders retain their existing cleanup policy.

## Loopback check

Use a disposable checkout of the pinned Host and the bindings branch containing
the sample Module. Install the Host toolchain with the `wasm32-unknown-unknown`
target. From the Core root, set `CARGO_TARGET_DIR` to an absolute scratch path
and run

```sh
python3 native-host/prepare-host.py --checkout "$host"
(cd "$host" && cargo build --locked -p spacetimedb-standalone)
python3 native-host/tests/idc.py "$bindings"
```

The check extends a private copy of the sample with the Core Peer Call signature,
a callback-free greeting and a two-Shard Transfer. A WASM Module echoes a native
call through its own outbox. The test sends SIGKILL to the Host child while the
sample is paused. The disconnect hook lets the test lose a reply after the
receiver has confirmed durability.

The sample uses the pending Import as the source fence and a saved arrival row
on the target. The source queues Release when it removes its copy. Shard Start
records both fences before delivery resumes. During Import both Shards can
hold fenced rows. Each restart must settle with the Character and its inventory
on exactly one Shard and both fences cleared. The full Module also updates
the Realm directory and hands off the World Session, as
described in [Character Transfer](../../docs/character-transfer.md).
