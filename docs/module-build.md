# Module build

`module/build.rs` discovers Package modules and the markers in `module/src/` and each installed
`packages/<name>/src/`, and generates registration arrays in `$OUT_DIR`. It fails the build on a
malformed marker, a missing table or primary key, or a Package table that sets its own `name`
(Package Teardown addresses tables by accessor);
`crates/lyracore-source-scan/tests/package_api_lint.rs` runs the tests of these. Core ships no enabled
Packages. Read `build.rs` for the markers and the generated files.

A delete marker must use `sweep_delete_<table_accessor>` and a transport marker
`sweep_transfer_<table_accessor>`; prefix stripping derives the table names. The
`character_owned!(not_transported, ..)` marker in the declaring file is the one statement of each
deliberate exclusion from the Character transport manifest, with a comment beside it when the
reason is not obvious. It still registers a transport arm, which exports an empty entry and
absorbs arriving rows.

Schedules due at the same virtual instant fire in arm order, and conformance traces observe that
order. `SAME_INSTANT_FIRING_ORDER` in `build.rs` fixes it for the tables that existed when the
registry became generated; a table it does not list fires after them, ordered by accessor. Removing
or reordering a listed entry changes recorded traces.

A debug-only source file must start with `#![cfg(feature = "debug_reducers")]`; discovery observes
that gate so an ordinary build cannot reference a function omitted by Rust.

To add a claimable table, add its `Table` variant and its arms in
`crates/lyracore-package-delta/src/schema.rs` (`ALL`, `as_str`, `parse`, `family`,
`is_key_column`, and `unclaimable_columns` when it excludes a column), its key in `delta.rs`, and
its applier in `module/src/package_import/`. `claim_columns::columns` is an exhaustive match in a
generated file, so the crate does not compile until you add `Table::<Variant> => &[],` to
`claim_columns.rs` by hand. Then run the catalogue test with `LYRACORE_BLESS=1`, which writes the
table's real columns into the generated files
([Package Delta format](package-delta-format.md#claimable-columns)).

`datascripts/runtime-scripts/events.json` supplies the event catalogue that the build turns into
`hook_dispatch.rs`; `generate-events.ts` reads it to emit the editor declarations.

The separate `package_api_lint` test checks Package source against `docs/package-api.md`. Code
generation does not run it. CI runs it after installing the Official Packages.
