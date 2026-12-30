# Whole Development reload

A save replaces the rules in one running Shard. Its writer, engine, scheduler, subscriptions and
connections stay open. The Host runs neither Shard Stop nor Shard Start. A restart opens the last
committed whole Module through the normal startup path. As on every restart, saved rows return and
live rows start empty.

## Interface for dev watch

Use the loopback listener of a Host started with `LYRACORE_NATIVE_DEV=1` and the Operator token.
The Operator must own the Shard. Stage the same immutable directory as for a native publish under
`LYRACORE_RULES_DIR`. Both directories must belong to the Host user and be private (0700).
Keep installed artifacts for recovery. The request never contains a path or code.

1. GET `/v1/database/{name}/native/reload` and require protocol 1 and `whole` in `kinds`.
   A new `session` means a new Shard lifetime. Reattach and install a whole build.
2. POST JSON to the same URL. Echo `protocol`, `shard`, `session`, `generation` and
   `patch_revision` from the last acknowledged state. Include a fresh string `request_id`,
   `kind` set to `whole`, and `source` and `artifact` as lowercase SHA-256 hex. The CLI identifies
   the frozen sources. The Host verifies the staged library against the artifact digest.
3. Remember the returned generation, revision and program after success. On a lost reply GET
   the same route with `?request_id=...` in the same session. Repeating an identical POST returns
   the same outcome. Resync on a stale generation. Times in microseconds cover preparation,
   the writer pause and the whole install through durability.
4. Run `debug_repair_after_publish` on initialization and when `columns_changed` is true.
   Keep repair due until it succeeds, even across another save.

The Host checks the header, descriptor, published contract, named signatures and migration while
the previous rules serve calls. It opens a disposable world for `native_shard_publish`. At a call
boundary it checks the old program again, stages the new descriptor and engine migration in one
transaction, then binds the real IDs. Only live rows cross the library boundary. Engine sequences
keep their position. The Host compares the counts and the BSATN bytes of the rows before committing. The
rows can come in another order.

Queued reducers resolve by name and signature on the writer. Timers keep the original scheduler
entry, deadline and row identity. Compiled subscriptions keep their bindings. Adding columns
recreates the affected engine table, so the Host refuses this when a subscription, schedule or
outbox still requires its old layout. For other tables it appends the declared defaults. The
engine handles the saved table rewrite.

## Rules library

The bindings export `lyracore_import_v1` alongside `lyracore_rules`. The Host passes the candidate
world, new table ID, concatenated BSATN rows and cumulative end offsets. Both slices live for one
call. The Host reuses the buffer for the next table. The generated Module resolves the table ID
and calls the live store's silent import to rebuild its indexes. A hand-written Module implements
`Module::import`. The ordinary publish ABI is unchanged.

A Rust TLS destructor may still need a library after its world closes. The loader retains
ABI-compatible images, including candidates that later fail validation. Each attempt retains
one library mapping and its private backing file until the Host exits. The immutable installation
is separate and reusable. At the switch the Host calls `lyracore_forget` of the old library, so its
rules keep no copy of the tables.

## Single functions

On supported Hosts the handshake offers `replace` and `clear` and reports `patch_abi` 2.

A replace stages an immutable library that is linked to the development image by its unique
name. The patch reads and writes the statics and thread-locals of that image, and brings none of
its own copies. Its exported `lyracore_base_v1` holds the address of `lyracore_dispatch_v2` as
the patch sees it. The Host refuses the patch when that is not the running image. The writer
passes `lyracore_lookup_v1` to the Module's `lyracore_dispatch_v2` between calls. The lookup
returns the new address for each slot, or null to restore its original body. A clear sends an
empty artifact and resets every slot.
Both operations advance the revision. A whole install resets it to zero. After both the Host
calls `lyracore_forget` before the next reducer, so no value that the old code computed stays held.

A panic unwinding through a replacement marks the call for rollback. The Module catches the
unwind at the existing ABI boundary. The Host checks the marker after each call, rolls back
live and saved writes and keeps the patch installed. A Host panic still fences the Shard.
An ordinary refusal also rolls back the call. Neither failure changes the revision.

No patch enters the stored program. The Host retains up to 4096 patch images per session
because a Rust TLS destructor can outlive a call. Restart the development Host to release
the mappings. Reattach the watcher to install the sources on disk.

## Loopback check

With the standalone Host in the debug target directory, run
`python3 -B native-host/tests/reload.py <bindings-checkout>` with `CARGO_TARGET_DIR` set.
The test builds release variants of the bindings sample. It uses a disposable loopback Shard and one
continuous WebSocket, compares each rule call with SQL and subscription deltas, checks timer
history and sequences, and kills the Host before and after commit. A second Shard exercises the
generated handles, including a deleted row, a unique lookup, an ordered range and the next
sequence value. Set `DOUBLE_TIMER=1` to make the first timer write its history twice.
The test must fail.

## Sample measurements

On shared x86-64 Linux, the Host used the dev profile at optimization level 1 with
`spacetimedb-core` at level 3 and debug assertions and overflow checks off for that crate.
The sample used the release profile. The writer clock starts inside the queued job and stops
after publishing the new dispatch. It includes the transaction, transfer, verification and
closing the old world. Preparation and the wait for durability are outside that pause.

The 50,000-row sample took 8.803 ms median and 15.542 ms worst over 20 whole reloads.
All 141 call results matched SQL and subscription updates, and 21 timers fired once each.
Repeating with the built libraries took 5.720 ms median and 12.141 ms worst over 20 reloads,
with 133 matching calls and the same timer history. Each retained library cost a median
744 KiB resident across 24 mapped images and about 1,119 KiB of file space for the sample.
These figures cover the sample's ordered map. The generated store check used three rows.
