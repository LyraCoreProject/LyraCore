# Making a Release

A [Release](../CONTEXT.md#releases) is one archive that runs a Realm with no toolchain. This page
says how one is made and checked. [`lyracore-cli`'s commands reference](https://github.com/LyraCoreProject/lyracore-cli/blob/main/docs/commands.md#releases)
describes the archive's contents and the commands a project folder runs.

## Build one

In a Source Checkout with the toolchains [requirements.md](./requirements.md) lists:

```sh
./lyracore build --version 0.1.0-alpha.1
```

It builds for the machine it runs on: the Native Host, the Module with `debug_reducers` and the
enabled Packages' Rust, the importer, a private `spacetime` CLI, the Bun that
[`datascripts/bun-downloads.json`](../datascripts/bun-downloads.json) pins, and the licences. The
archive and its `.sha256` go to `target/lyracore-release/`. A Release built this way from a
changed checkout is a [Custom Release](../CONTEXT.md#releases).

To ship a new Bun, change `engines.bun` in `datascripts/package.json` and the version, the four
archive digests and the `LICENSE.md` digest in `bun-downloads.json` together. Bun publishes the
archive digests in `SHASUMS256.txt` beside each release.

## The Official Release

[`.github/workflows/release.yml`](../.github/workflows/release.yml) makes the
[Official Release](../CONTEXT.md#releases) for Linux x86_64. It runs on a `v*` tag, on a
manual run with a version, and on a pull request that changes the workflow.

1. `build` runs `./lyracore build` on a clean checkout on Ubuntu 22.04, so the Release runs on glibc
   2.35 and later.
2. `clean-machine` takes only the archive to a runner with Rust removed and no SpacetimeDB or Bun.
   It checks the digest, makes a project folder, runs `start` and `account create`, checks that the
   world listener sends a 1.12.1 authentication challenge, checks that `dev up` is refused, and stops
   the Realm.

The archive is the run's artifact. The workflow publishes no GitHub Release.

## Ship an alpha

1. Run the workflow on `main` with the version, and check both jobs pass.
2. Tag that commit `v<version>` and push the tag. The workflow runs again and keeps the archive.
3. Make the GitHub Release by hand from the tag and attach the archive and its `.sha256`.

An alpha has no update path. A new alpha needs a new project folder and a new `lyracore import`.
