---
name: release-0-1-plan
description: "LyraCore 0.1 bundled binary release, decisions agreed 2026-10-26 (platforms, Rust Packages, project folders)"
metadata:
  type: project
  modified: 2026-12-10T08:18:13.183Z
---

LyraCore 0.1 is a bundled binary release: prebuilt Native Host, Module wasm, importer, the `lyracore` CLI and Bun, one tarball per platform, built by Core CI on a tag. Decided with the user on 2026-10-26:

- Platforms: Linux x86_64 and macOS. The user's rule: a platform the source path supports ships in the release.
- A Package with Rust (`src/mod.rs`) is refused in release mode and points to the source checkout.
- A release Realm lives in a project folder made by `lyracore init <dir>`, several per machine.
- Security hardening is deferred until 1.12 is feature complete; `debug_reducers` stays on.

Decided with the user on 2026-12-10:

- The user wants 0.1 out now, to get people using it. This lifts the deferral in [[roadmap-finish-1-12]] for the release only.
- Names, replacing "tiers": **Official Release** (Core CI builds it on a tag), **Custom Release** (`lyracore build` makes it from a checkout, enabled Rust Packages compiled in), **Source Checkout** (the clone). The user first floated "Lite" for the first and accepted these instead. Say "Release", not "bundle".
- `lyracore build` targets the host it runs on. No Windows, no containers or cross-compiling.
- A Release starts and stops with `lyracore start` / `lyracore stop`; `lyracore dev …` stays Source Checkout only.
- First scope: Linux x86_64 only, macOS once its Host builds in CI.
- Quickstart is a chooser by intent: "I want to run LyraCore" (Official Release) and "I want to change core systems" (Source Checkout, ending in `lyracore build`).
- The Official Packages `playerbots` and `dungeons` contain Rust; the user chose to leave them out ("for now"), so they need a Source Checkout.

**Why:** a git checkout plus three toolchains is the main barrier for people building on LyraCore.

**How to apply:** ask before tagging or publishing.
