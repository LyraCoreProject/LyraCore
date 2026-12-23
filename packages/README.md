# Packages

Each folder here is an enabled Package. The build compiles its `src/` into the Module, and
`lyracore client sync` installs its `client/` half. A Package can also contain Runtime Script
sources in `scripts/`, Datascript sources in `datascripts/`, or generated artifacts in
`data/.generated/`. Any one of these is enough. Core ships no enabled Packages.

Start with the Reference Package ladder in the
[Official Package Collection](https://github.com/LyraCoreProject/packages#packages), then use
`./lyracore packages new NAME [--from RUNG]` or `./lyracore packages add NAME`. In a Source Checkout
both fetch the collection tag matching the Package API version in
[`docs/package-api.md`](../docs/package-api.md). In a project folder, `packages add NAME` fetches the
collection commit that the Release was tested with, or that tag if the Release records no commit.
A missing tag or commit refuses the operation. A folder or Git URL passed to `packages add` keeps its own
source rules. Review a Package as you would a Core patch: its Rust is trusted Module code.

A Release's project folder has a `packages/` folder too, for Packages without Rust. Add them by
name, or from a folder or Git URL, and run `lyracore packages apply`. Rust Packages, `packages new` and `client sync`
need a Source Checkout. `lyracore build` there makes a Custom Release with your Rust Packages, and you
make a new project folder for it.

## Applying packages

The Realm must be running: `./lyracore dev up`, or `lyracore start` in a project folder. After creating,
installing or changing a Package, run `./lyracore packages apply`. It shows its plan and asks for `yes`;
`--yes` answers in advance. It builds
missing or stale artifacts, publishes the Module when Rust Packages or pending Package Teardown
need it, and applies spell Package Deltas and Script Artifacts. A Datascript build needs Bun and a
Base Snapshot, which is built from the vmangos snapshot and your own client data. Run `lyracore import`
first. `--check` validates the plan without Realm writes. Client
content uses `lyracore client sync` separately. For flags and retry behavior, see the
[CLI commands](https://github.com/LyraCoreProject/lyracore-cli/blob/main/docs/commands.md).

## Building source

`lyracore packages build` builds artifacts without applying them. Datascript Package Deltas and
Build Identities stay local under `data/.generated/`. Never commit a Package Delta to the
collection.

Runtime Scripts use `scripts/*.ts` or `scripts/*.lua`. Each file declares one named function and
one unconditional top-level Event Binding, for example `events.player.onLogin(welcome)`. The event
catalogue (`datascripts/runtime-scripts/events.json`) generates the TypeScript and Lua editor
declarations. `packages build` records stable Script Identities in the Package-root
`script-ids.json` and emits a Script Artifact; commit both, and the `script.identity` file beside the
artifact, with the sources. A filename change
creates a new Script Identity, and the full script name must fit the Script Artifact format's
64-character limit. Existing `@event` and `@id` Script Directives still build; the builder refuses
a disagreement between recorded identities, legacy directives and an existing artifact.

Rust Packages seed Package Config with `crate::package::ensure_config_default` and read it through
`game_package_config`. On a running Realm, `packages disable` asks for confirmation and runs Package
Teardown, which deletes the Package's table rows and its Package Config. It then moves the folder to
`.lyracore/packages-disabled/`. On a stopped Realm it only moves the folder. For a Package without
Rust it also only moves the folder, whether the Realm runs or not: data, Package Config and Runtime
Scripts already applied to the Realm stay in place. `packages enable` moves the folder back. Folder location is the enabled
state. Run `packages apply` after either command.
