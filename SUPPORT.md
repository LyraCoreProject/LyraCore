# Getting help

LyraCore 0.1 is an early release, maintained by a few people in their spare time. There is no support contract
and no hosted service.

## Look here first

| Your situation | Where to look |
|---|---|
| You want to run a server without the source | [`docs/quickstart-release.md`](./docs/quickstart-release.md): the Official Release, `lyracore init`, `start`, import and accounts. |
| You cloned it and want a running realm | [`docs/quickstart-source.md`](./docs/quickstart-source.md): prerequisites, `./lyracore dev up`, accounts, `realmlist.wtf` and LAN play. |
| The stack does not start, a port is busy, `doctor` complains, or the client does not connect | [`docs/troubleshooting.md`](./docs/troubleshooting.md), one entry per failure with the message it prints. |
| What a CLI command does, and whether it is safe | The [CLI command reference](https://github.com/LyraCoreProject/lyracore-cli/blob/main/docs/commands.md) in the `lyracore-cli` repository. |
| How the server works | [`docs/architecture.md`](./docs/architecture.md). |
| You want to change something | [`CONTRIBUTING.md`](./CONTRIBUTING.md). |
| Where world content comes from | [`docs/data-ingestion.md`](./docs/data-ingestion.md). |

Before you report a problem with a Release, run these in the project folder:

```bash
lyracore status
lyracore logs
```

`status` shows what runs. `logs` shows the Host and Module log. A Release has no `doctor` command.

In a Source Checkout, run:

```bash
./lyracore doctor
./lyracore dev status
```

`doctor` finds a wrong toolchain version or a port held by another process. `dev status` finds a
running stack whose node has no published Module.

### Let your coding agent look into it

If you use a coding agent, such as Claude Code or Codex, start it in your project folder or checkout and
paste this:

```text
Download https://raw.githubusercontent.com/LyraCoreProject/LyraCore/main/docs/triage.md with curl, read all of it and follow it.
```

It asks what went wrong, looks for the cause on your machine and checks whether we already know the
problem. Then it offers a fix or drafts a report. It changes and posts nothing without your approval.
[`docs/triage.md`](./docs/triage.md) is the page that it follows. This works with every Release.

## Where to ask

Use [GitHub Issues](https://github.com/LyraCoreProject/LyraCore/issues) for bugs, questions and
proposals. For a bug, give the quickstart step you were on and the log that shows the failure. Add the
Release version, or for a Source Checkout the commit and your `./lyracore doctor` output. For a question, say what you expected and what you saw.

Never report a security problem in a channel or a public issue. [`SECURITY.md`](./SECURITY.md) says how
to report one and what counts. Report harassment or abuse in a private message to a maintainer on the
[LyraCore Discord](https://discord.gg/Gakp3XF3D4).

This repository and that Discord server are the only official channels.

## What is in scope

We support:

- The Official Release on Linux x86_64, as [`docs/quickstart-release.md`](./docs/quickstart-release.md)
  describes. The [release notes](./docs/release-notes-0.1.md) list its known limits.
- The local development fixture on Linux and macOS: `./lyracore` and everything
  [`docs/quickstart-source.md`](./docs/quickstart-source.md) describes.
- WSL2 with Ubuntu on Windows, as [`docs/windows.md`](./docs/windows.md) describes. We have not
  tested that route ourselves yet.
- An unmodified 1.12.1 build 5875 client over loopback or a private LAN.
- The seeded world that the Module's `init` reducer writes. It needs no client data import.
- Errors in this repository, such as a broken command, a stale document or a dead link.

We close these as out of scope:

- Public or VPS hosting. [`SECURITY.md`](./SECURITY.md) says why.
- Native Windows, Git Bash, and WSL 1. Use WSL2.
- A client that is not build 5875, or a modified or launcher-patched client.
- Requests for game data: a client, or MPQ or DBC files. This project distributes none of them and
  does not say where to find them. For the world database, see
  [importing the world](docs/importing-the-world.md): the importer downloads it from its publisher.

A problem that appears only after your own content import is still worth a report. Say so in it,
because the test suites run against the seeded world, not yours.

## Response times

We work through [issues](https://github.com/LyraCoreProject/LyraCore/issues) by priority label, `P1`
(blocks play, or a live regression) first and `P4` last. A quiet issue is not a rejected one. An
issue with **How to check** waits for a person with a real game client, and we have fewer of those
than engineers.

A pull request is the fastest way to get a fix. [`CONTRIBUTING.md`](./CONTRIBUTING.md) says how to make
one and how we judge it.
