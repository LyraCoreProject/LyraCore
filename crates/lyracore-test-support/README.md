# Private integration fixtures

`Standalone` owns an isolated SpacetimeDB process, an Owner Token and database storage. Tests
can publish the selected Core Module, call reducers, read durable state and retain failure logs.
The test Module enables `debug_reducers`, `package_test_fixture` and `conformance_test_fixture`.
The Package fixture registers an inert Package named `test_fixture` for Core's ownership and
teardown tests; normal publishes omit it. The comments on each function in `src/` describe the API.

Core tests use this crate's workspace. Package test runners set `LYRACORE_TEST_CORE` to the explicit
Core checkout used for both builds and evidence. Package-specific setup and assertions belong in
the Package repository.

Durable tests write rows with `Standalone::insert_row`; an Architecture Test in
`crates/lyracore-source-scan/src/tripwires.rs` refuses a raw `INSERT INTO` there.

SpacetimeDB closes a `ReducerConnection` whose client sends nothing for 30 seconds and drops it 10
seconds later when the client reads nothing; the Module then closes its World Session. A test that
leaves a connection waiting while another one advances the clock calls `keep_alive` on it each
batch.

`WorldSessionObserver` routes `NativePacket`s as the Native Host does. The Host's own router in
`native-host/src/feed.rs` cannot be linked by tests, so the two must change together.

The fixture speaks SpacetimeDB's `v1.json.spacetimedb` protocol and needs no generated Module
bindings. See [ADR 0005](../../docs/adr/0005-1-12-conformance.md) for the conformance boundary.
