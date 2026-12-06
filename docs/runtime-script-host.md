# Runtime Script Host

The Runtime Script Host contains the Lua interpreter used by Runtime Scripts.

Each invocation gets a fresh environment and a staging buffer, and is bounded by fuel
(`module/src/runtime_script.rs`). A host operation a script calls does not touch the world; it
appends a `StagedEffect`. Only a fully successful invocation returns its effects, which the caller
commits through core gameplay operations. A syntax, runtime, or fuel failure returns a
`ScriptDiagnostic` and drops every effect that invocation staged.

`run_event` is the failure boundary: it invokes each Runtime Script in turn, commits the ones
that succeeded, and collects a bounded diagnostic for the ones that did not. One bad script
never stops the next one, and never stops the core work that follows.

## Host operations

The script-facing names are the host operations in `module/src/runtime_script.rs`, the `event`
table, and the payload fields in `datascripts/runtime-scripts/events.json`. Existing compiled Script
Artifacts depend on them, so do not rename one. Top-level source runs before the handler on each
Invocation; its Host Operations share the same Staged Effects and failure boundary.

A chunk that returns a number answers the caller that asked; returning nothing, or anything that
is not a number, answers nothing. Only `ask_event` reads an answer. `run_event` discards it,
because a core hook event has no caller waiting on one.

An Entity Handle is opaque: a script cannot read a guid out of it and cannot mint one, and every
field is a snapshot taken before the script ran. Scalar 64-bit identifiers use decimal strings to
preserve their value in TypeScript. New event payload fields use camelCase. Existing Entity Handle
fields keep their snake_case names for compatibility.

A host operation called with a missing entity, the wrong type, an out-of-range amount, or past the
staging cap raises a Lua error, and the Invocation drops all staged effects.

## What an Invocation is allowed

`ALLOWED_GLOBALS` and `ALLOWED_LIBRARY_MEMBERS` list the environment, name by name. A name outside
those lists is nil inside a Runtime Script. Lua state ends with its Invocation.

## Compiler compatibility

Piccolo 0.3.3 passes a trailing table constructor's element count as an extra call argument.
The Lua printer wraps that argument in a one-parameter function, which returns only the table.
Parentheses do not fix the call's argument count. Applying this in the Lua printer also covers
calls emitted by the transpiler and its library helpers.

The builder compiles each Runtime Script separately so legacy `script()` declarations cannot
collide. It writes an independent compiler configuration with absolute plugin paths because TSTL
resolves plugins relative to that temporary configuration. The committed fuel workload is compiled
by the same toolchain and executed by the Module tests.
