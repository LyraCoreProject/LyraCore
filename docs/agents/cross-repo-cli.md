# Cross-repo LyraCore CLI changes

`./lyracore` is a small launcher. The command's Rust source is in
[`LyraCoreProject/lyracore-cli`](https://github.com/LyraCoreProject/lyracore-cli), not in this checkout.
`.lyracore-cli-rev` names the CLI commit that the launcher builds on its next run.

A change to a command is therefore two pull requests: one in `lyracore-cli`, then one here that moves the
pin.

1. Clone `lyracore-cli`, or your fork of it, and branch from its newest `main`.
2. Implement and test through the CLI's `ProcessRunner` and `ProcessInspector` seams and their fake
   adapters. A check must stay read-only unless the command explicitly owns a mutation.
3. Run `cargo test` and `cargo +1.85 check` in the CLI checkout.
4. Open the pull request there. The pin can name only a commit that is in the `lyracore-cli` repository
   itself, so a change from a fork must merge first.
5. Set `.lyracore-cli-rev` here to the full SHA of that commit. Run `./lyracore --help`, then the changed
   command with safe arguments. Check that it installs and shows the new behaviour before you say that it
   works. A contributor can leave this step to a maintainer.

`.lyracore/cli/<rev>/` is an installed cache. An edit there cannot be reviewed, and disappears when the pin
moves.
