# Release notice inputs

Use the CLI from [lyracore-cli#135](https://github.com/LyraCoreProject/lyracore-cli/pull/135)
and the World Editor from [Meld#21](https://github.com/LyraCoreProject/Meld/pull/21)
or their merged revisions. The launcher installs the CLI from its pinned Git revision.
Keep that Cargo checkout until packaging finishes.

The CLI runs `release.py generate` after installing the Datascript dependencies.
For an Official Release it then unpacks the archive's licences and installed npm
packages into a fresh directory, runs `release.py verify` offline and writes the
checksum only on success. A changed text, missing index entry or absent crate row
stops the build. The verifier prints file sizes and counts for the Release log.

## Cargo inputs

The inventory uses Cargo 1.97.1 from rustup. For Linux x86_64 the generator checks
the installed Cargo executable against the SHA-256 in `rust.py`. Use the executable
from the [official distribution](https://static.rust-lang.org/dist/2026-07-16/cargo-1.97.1-x86_64-unknown-linux-gnu.tar.xz)
when updating that digest. Cargo itself resolves the locked targets, features and
paired roots. This preserves feature unification across programs built together.
`cargo tree -e normal,no-proc-macro` gives the target dependencies. `cargo metadata`
locates their manifests and sources. Build tools can still add native code, so
review the pinned native inputs separately.

The source of each native text is on its first line. Rust.txt is the plain text
of the toolchain's `share/doc/rust/COPYRIGHT-library.html`. The supplements come
from exact upstream revisions for crates or packages that omit the repository
licence from the published archive. See `MIT_DECLARATIONS` for upstream trees
that declare MIT without a separate notice. The standard MIT terms carry no
invented copyright line.

## Updating the prebuilt Bun inventory

Use a checkout of bun-v1.4.3 with the vendor sources at the commits from
`scripts/build/deps/lolhtml.ts` and `scripts/build/deps/rust-argon2.ts`.
For this release those are oven-sh/lol-html at
`725ce499aa9b71e38b7a2d0a9fbb6d7294a4079e` in `vendor/lolhtml` and
sru-systems/rust-argon2 at `ed81866f163f0c7026aa6fd8388adf37242eb32a`
in `vendor/rust-argon2`. From the Core root run the following with
`BUN_SOURCE` set to the Bun checkout.

```sh
PYTHONPATH=packaging/notices python3 -B - <<'PY'
import os
from rust import HERE, graph, render, verify_cargo

verify_cargo()
programs = dict(graph(os.environ["BUN_SOURCE"], ["bun_runtime"]))
(HERE / "files/Bun-Rust.txt").write_text(render(programs, bun=True))
PY
```

Review the fork commits, licences, source links and patch list in `source.txt`
and `release.py` when updating Bun. A source link does not provide a relink kit.
The lock inventory cannot establish the exact contents of a third-party binary.
