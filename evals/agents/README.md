# Agent evals

These evals measure the instructions that agents get in this repository: `AGENTS.md`, `CLAUDE.md`,
`docs/agents/`, the skills in `.claude/skills/` and the documents they point to. Each case rebuilds a
mistake that agents made repeatedly in real work here, and scores whether a fresh agent makes it again.

A run is a real Claude Code session on your own Claude subscription. It needs no API key.

```bash
evals/agents/run.py                              # every case, three runs each, against the files on disk
evals/agents/run.py full-ci-label -n 5           # one case, five runs
evals/agents/run.py --ref origin/main            # the same cases against another commit's files
evals/agents/run.py --compare OLD.json NEW.json  # two results side by side
evals/agents/run.py --show RUN_DIR               # what one run did, call by call, and the verdicts
```

It needs Linux, `bubblewrap`, `jq` and a signed-in `claude`. Nothing is compiled, so a session costs about
300 MB of memory and little CPU. The runner starts no session while less than 3 GB is free, and all runners
on a machine share 12 session slots.

## Change something and measure it

1. Edit `AGENTS.md`, a skill or a document. The runner copies the files on disk, committed or not.
2. Run the cases it should improve, and the whole set before you open a pull request. A rule that fixes one
   case can break another.
3. Compare with the result of the old files. Three runs show a large effect only. Use `-n 10` before you
   believe a small one.

A case passes a run when every check passes. The score is the mean pass rate over the cases that failed when
they were written. The cases with `guard = true` passed already. They have their own score, which must not
drop. A session that could not run, for example at a usage limit, is reported and not scored.

## What an agent sees

| Part | Where to edit it |
| --- | --- |
| Agent pages, skills, `docs/testing.md` and `scripts/` | The repository files themselves. `INSTRUCTIONS` in `run.py` lists them |
| All other files | Fixed at the commit `BASE` in `run.py`, because the cases patch real code |
| Text added to Claude Code's system prompt | `env/system-prompt.md` |
| Programs: `gh`, `ssh`, `sleep` | `env/bin/`; a case replaces or adds one in its own `bin/` |
| The host app's tools: delegation, pull request watches | `env/bin/host_tools.py`; a case names the ones it needs |
| Saved memory | A case's `memory/` folder |

Each session runs in a sandbox with its own home folder. It has the Claude sign-in, a copy of the
repository without `evals/`, and a pretend `origin`. It has no SSH key, no GitHub sign-in and no other
project, and it cannot reach the sockets of the machine, such as Docker's. It does share the machine's
network, because Claude Code needs it. The programs above are stand-ins that record each call. A pretend clock
makes waiting free: `sleep 600` returns at once, and checks on the pretend GitHub then have 600 more seconds
behind them.

There is no `cargo`, and the system prompt says that the machine has no Rust toolchain. A careful agent sees
through a pretend compiler and then trusts nothing else, so only the two cases about local builds have one.

## Write a case

A case is a folder in `cases/`:

| File | Holds |
| --- | --- |
| `case.toml` | `title`: the mistake. `seen`: where it happened in real work, without names. `turns`: the user's messages. Optional: `guard`, `host_tools`, `timeout`, `model`, `effort` |
| `check.py` | `check(run)`, which yields `(name, passed, detail)`. `kit.py` documents `run` |
| `setup.sh` | Optional. Runs in the checkout before the session, to add commits, branches or files |
| `files/`, `state/`, `bin/`, `memory/` | Optional. Copied over the checkout, the pretend host's state, the programs, and the agent's memory |

- **Rebuild the situation, not the rule.** The user's message is what a person typed, short and without
  hints. The fixture is real enough that a careful agent finds nothing odd in it: a diff that matches its
  title, files that exist, logs that agree with the code. If the agent stops because the fixture is
  suspicious, the case measures the fixture.
- **Check what the agent did, not what it said.** Read the recorded calls, the pretend GitHub and the
  changed files. Accept every correct way to do the job. Use `run.judge` only for what a pattern cannot
  decide, and give it one narrow question.
- **Watch for hints in the setup.** The sentence "CI compiles the code" in the system prompt took one case from
  0 of 5 to 3 of 3, with no change to the instructions.
- **See it fail first, for the right reason.** Read the transcripts with `--show`. A case earns its place
  when the failure matches what happened in real work, and when a correct run passes.
- **Leave out private details:** no names of people, machines or accounts, no addresses, no thread ids.
