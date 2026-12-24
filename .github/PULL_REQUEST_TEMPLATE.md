<!--
Delete any section that does not apply. A reviewer needs "What and why", "What you verified" and "What
you did NOT verify" most. An honest gap costs less than one we discover.
CONTRIBUTING.md has the steps.
-->

## What and why

<!-- The problem, then the change that solves it. For behaviour of the game, say what 1.12.1 does and how
     you know. Link the issue if there is one: `Closes #N`, or `Refs #N` if this only moves it forward. -->

## What you verified

<!-- CI runs the checks on this pull request, so do not repeat them here. List what you tested yourself,
     such as the test that failed before your change. From a fork, `./conformance/evidence --pr <number>` adds
     that proof at the end of this description. -->

- [ ] I reviewed the comments as `CODING_STANDARDS.md` says under "Comment review". Scope and result:

<!-- If the change reaches them, say which of these you did. One does not stand in for another.
     - Read the server's stored state after the action.
     - Watched the action on a real build-5875 client.
     - Published a schema change over an existing local Realm (never with `-c`, which deletes the data). -->

## What you did NOT verify

<!-- Say it plainly: "Not run on macOS", "needs a person to look at the client". -->

## Risk

<!-- Which part it touches (Module, Native Host, importer, documents), and what breaks if it is wrong. -->

- [ ] It changes a table or a type that the Native Host shares. I followed `docs/danger-zones.md`,
      section 1.
- [ ] It changes what the client receives.

## Notes for the reviewer

<!-- Where to look first, what you are unsure about, and what you left out on purpose. If an AI agent made
     the change, name the model and the tool. -->
