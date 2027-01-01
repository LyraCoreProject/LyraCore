# Packages

Each folder in `packages/` is an enabled Package. Core ships no enabled Packages.

A Package contains at least one of the following. Any one is enough.

| Path | Contents | Handled by |
| --- | --- | --- |
| `src/` | Rust source | The build compiles it into the Module. |
| `client/` | The client half of the Package | `lyracore client sync` installs it. |
| `scripts/` | Runtime Script sources | See [Runtime Scripts](#runtime-scripts). |
| `datascripts/` | Datascript sources | See [Building source](#building-source). |
| `data/.generated/` | Generated artifacts | See [Building source](#building-source). |

Review a Package as you would a Core patch. Its Rust runs in the Host with all rights of your user, and it can
read and change your files.

## Getting a Package

Start with the Reference Package ladder in the
[Official Package Collection](https://github.com/LyraCoreProject/packages#packages). Then run one of:

```sh
./lyracore packages new NAME [--from RUNG]
./lyracore packages add NAME
```

What these commands fetch from the collection depends on where you run them:

- **Source Checkout:** both commands fetch the collection tag that matches the Package API version in
  [`docs/package-api.md`](../docs/package-api.md).
- **Project folder:** `packages add NAME` fetches the collection commit that the Release was tested
  with. If the Release records no commit, it fetches the matching tag.

If the tag or commit is missing, the operation is refused.

`packages add` also accepts a folder or a Git URL. Those keep their own source rules.

## Source Checkouts and Releases

A Release's project folder also has a `packages/` folder, for Packages without Rust. Add them by
name, or from a folder or Git URL, then run `lyracore packages apply`.

Rust Packages, `packages new` and `client sync` need a Source Checkout. To include your Rust Packages
in a [Custom Release](../docs/releasing.md#build-one), run `lyracore build --version 0.2.0+myname`
in a checkout of 0.2.0. The version is required. Use `+` before your name so a later Release can
update the Realm.

Make a new project folder for that Custom Release, or [move a Realm to
it](../docs/updating.md#a-custom-release).

## Applying packages

After you create, install or change a Package, run:

```sh
./lyracore packages apply
```

The Realm must be running. Start it with `./lyracore dev up`, or with `lyracore start` in a project
folder.

`packages apply` then:

1. Builds missing or stale artifacts.
2. Shows its plan and asks for `yes`.
3. Publishes the Module, if Rust Packages or a pending Package Teardown need it. Every player must then log
   in again.
4. Applies spell Package Deltas and Script Artifacts.

It applies no other game data, and refuses to run while an enabled Package claims another table. So a
Package cannot add or change quests, items or creatures this way. Only a Package with Rust can do more
on the server.

| Flag | Effect |
| --- | --- |
| `--yes` | Answers the confirmation in advance. |
| `--check` | Validates the plan without writing to the Realm. |

While you write a Package, `lyracore packages watch` does steps 1 and 4 again after each save, and asks only once.
It never publishes, so players stay online. Edit the installed copy in `packages/`. After a change to Rust, run
`packages apply`.

The first spell change after the Shard starts runs a full spell import. While the same base is in
memory, the Shard applies later spell and effect edits in one transaction. Dropping a claim restores
the imported value. Another import, a change of inputs or a restart can require a full import again.
Use `lyracore packages apply --force-all` to run it explicitly.

Client content is not part of `packages apply`. Install it separately with `lyracore client sync`.

For flags and retry behavior, see the
[CLI commands](https://github.com/LyraCoreProject/lyracore-cli/blob/main/docs/commands.md).

### Datascript requirements

A Datascript build needs Bun and a Base Snapshot. The Base Snapshot is built from the vmangos
snapshot and your own client data. Run `lyracore import` first.

## Building source

To build artifacts without applying them, run `lyracore packages build`.

Datascript Package Deltas and Build Identities stay local under `data/.generated/`. Never commit a
Package Delta to the collection.

### Runtime Scripts

Write Runtime Scripts in TypeScript, as `scripts/*.ts` files. Each file declares:

- one named function
- one unconditional top-level Event Binding, for example `events.player.onLogin(welcome)`

The event catalogue, `datascripts/runtime-scripts/events.json`, generates the editor declarations.

`packages build` records stable Script Identities in `script-ids.json` at the Package root, and emits
a Script Artifact. Commit all of the following with the sources:

- `script-ids.json`
- the Script Artifact
- the `script.identity` file beside the artifact

Naming rules:

- Changing a filename creates a new Script Identity.
- The full script name must fit the 64-character limit of the Script Artifact format.

In 0.1 and 0.2, `scripts/*.lua` files and the older `@event` and `@id` Script Directives still build.
Both will be removed in 0.3, so do not use them in new scripts. The builder refuses to build if the
recorded identities, the legacy directives and an existing artifact disagree.

## Package Config

Rust Packages seed Package Config with `crate::package::ensure_config_default` and read it through
`game_package_config`.

## Disabling and enabling

A Package's folder location is its enabled state. Run `packages apply` after `packages disable` or
`packages enable`.

`packages disable` moves the folder to `.lyracore/packages-disabled/`, or refuses and changes nothing:

| Package | Behavior |
| --- | --- |
| Rust, and the Realm runs | Shows the rows of the Package on each Shard and asks. After a yes it deletes them, stops the Package and moves the folder. Its Characters stay as Dormant Characters. `packages apply` then publishes without the Package. |
| Rust, and the Realm has data and does not run | Refuses. Only the running rules can empty the tables of the Package. |
| Rust, and no Realm ever ran in this folder | Moves the folder. |
| Rust, in a Custom Release that has it built in | Refuses. A Release that was built without the Package cannot take over a Realm that has rows in its tables. |
| Without Rust | Moves the folder. Data and Package Config stay in the Realm. The next `packages apply` removes the artifacts that it applied. |

`packages enable` moves the folder back. It does not bring rows back.
