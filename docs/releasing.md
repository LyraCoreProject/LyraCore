# Making a Release

A [Release](../CONTEXT.md#releases) is one archive that runs a Realm with no toolchain. This page
says how one is made and checked. [`lyracore-cli`'s commands reference](https://github.com/LyraCoreProject/lyracore-cli/blob/main/docs/commands.md#releases)
describes the archive's contents and the commands a project folder runs.

## Build one

In a Source Checkout with the toolchains [requirements.md](./requirements.md) lists:

```sh
./lyracore build --version 0.2.0+myname
```

`--version` is required. Use the version of your checkout and add `+` and a name of your own.
`lyracore update` ignores the part after `+` when it compares versions. For example, it can move a Realm
from `0.2.0+myname` to `0.2.1+myname`. If your Release includes Rust Packages, [include them in the
next Release too](./updating.md#a-custom-release).

You can still choose a name such as `custom-local`, but it has no Release Line. No later Release can
update its Realm. The same limit applies to `0.2.0-custom.1`, a test build that comes before the 0.2 line.

The command builds a Release for the machine it runs on. It includes the Native Host, the Module with
`debug_reducers` and the enabled Packages' Rust, the importer, a private `spacetime` CLI, the Bun that
[`datascripts/bun-downloads.json`](../datascripts/bun-downloads.json) pins, and the licences. It
contains the [World Editor](./world-editor.md) only with `--editor DIR`, where `DIR` holds a built
`Meld`, its `LICENSE` and its `THIRD_PARTY_NOTICES.md`. The archive and its `.sha256` go to
`target/lyracore-release/`. A Release built this way from a changed checkout is a [Custom
Release](../CONTEXT.md#releases).

To ship a new Bun, change `engines.bun` in `datascripts/package.json` and the version, the four
archive digests and the `LICENSE.md` digest in `bun-downloads.json` together. Bun publishes the
archive digests in `SHASUMS256.txt` beside each release.

## Native rules

The compiler makes faster rules when it knows which code runs often. `--tuned` measures that and uses it:

```sh
rustup component add llvm-tools
./lyracore build --version 0.2.0+myname --tuned
```

The CLI builds the Native Host first. Then it runs
[`scripts/build-release-rules.py`](../scripts/build-release-rules.py):

1. It builds the rules with counters.
2. It starts the Host on loopback with these rules and plays
   [`release_load.py`](../native-host/release_load.py) to them: 40 players that run, fight and cast, and 800
   creatures that wander and fight on invented ground. Then five players run through a dungeon with 500
   creatures that attack them and follow AI rules. No world data is needed.
3. It merges the counts into `target/release-rules/rules.profdata`.
4. It builds the library again with that profile. This library goes into the archive.

On Linux x86_64, both builds call the functions of other crates directly. By default, rustc reads the address of
each such function from a table first, and a move of a player then reads about 50 more cache lines. The rest of
the table stays read-only while the Host runs. [`direct-calls.patch`](../native-host/direct-calls.patch) does the
same for the Host.

If a step fails, the build of the Release fails. It never ships rules without the profile in their place.

On a GitHub runner with 16 GB of memory and 10 GB more swap, the script takes 10 minutes, and 15 on a slow one.
A build of the same rules without a profile takes 6 on the fast one. The compiler gives less effort to code that
the load does not reach. When a new kind of work becomes frequent on a Realm, add it to the load.

Each build of a Release records a new profile, so the profile always fits the code. Two recordings count
slightly different numbers, so two builds of one commit are not equal byte for byte. The workflow keeps the
profile as the artifact `rules-profile`. It holds only function names and counts.

No other build uses a profile, also not the Release build of a pull request. `dev watch` compiles with the
`dev-reload` profile of `Cargo.toml` and stays as fast as before.

## The Official Release

[`.github/workflows/release.yml`](../.github/workflows/release.yml) makes the
[Official Release](../CONTEXT.md#releases) for Linux x86_64. It runs on a `v*` tag, on a
manual run with a version, and when a pull request that can change the archive gets the `full-ci` label.

1. `packages` tests the Official Packages. [`scripts/packages-ref`](../scripts/packages-ref) looks in
   `LyraCoreProject/packages` for a branch named after the branch or tag being built, then for the base
   branch of a pull request, then for `main`. The archive records the commit that passed, so no later
   push to that repository changes what a Release installs.
2. `meld` builds the World Editor from the commit in `.lyracore-editor-rev`, on Ubuntu 22.04.
3. `build` runs `./lyracore build --version "$VERSION" --editor "$RUNNER_TEMP/editor"` on a clean
   checkout on Ubuntu 22.04, so the Release runs on glibc 2.35 and later. For a tag and a manual run
   it adds [`--tuned`](#native-rules). The jobs below check that same archive.
4. `editor` checks the World Editor against the Native Host, Module and importer in the archive.
5. `clean-machine` takes the archive to a runner with Rust and Go removed and no SpacetimeDB or Bun.
   It checks the digest, makes a project folder, runs `start` and `account create`, checks that the
   world listener sends a 1.12.1 authentication challenge, checks that `dev up` is refused, installs
   WebKitGTK 4.1, starts the bundled World Editor, and stops the Realm.
6. `update` moves a Realm from the first Release of the line to this one with `lyracore update`, after an
   update that fails. [`packaging/first-release.sha256`](../packaging/first-release.sha256) names that
   first Release. Replace the line in it when a new line, such as 0.2, has its first Release. For that
   first Release, two copies of it stand in: a release candidate, and a later release. For a release of 0.2,
   the check also moves two Realms from the last 0.1 release on GitHub to 0.2. One starts on that
   last 0.1 release. The other starts on 0.1.0 and updates to the last 0.1 release first. The check
   compares `module/tests/schema-0.1.json` with the schema of the last 0.1 release, because the tests
   of the rules trust that file. A Realm moves to 0.2 only from 0.1.2 on.

   Before the first start on 0.2, the check verifies that the conversion changed only the Module and kept every
   stored row, timers included. On the Realm of the last 0.1 release it also kills the update after each of nine
   steps, runs the update again, and checks the Release, the stored rows and the login of the Character. On the
   Realm of 0.1.0 it does this only after the conversion. This part needs a C compiler.

   In every move, a Character learns the spell of a Package, and casts it before and after the update. From 0.2
   on, the check also reads the [Realm Record](./danger-zones.md#the-realm-record), and this release must refuse
   the data of a later one.

   The check needs ports 3724 and 8085. To run it by hand on two archives, each with its `.sha256` beside it:
   `python3 native-host/release_update.py NEW.tar.gz --from OLD.tar.gz`. The check has no imported
   world. So before you publish a release, also update a copy of a project folder that has a full world and a
   played Character, then run `lyracore import check` in it. Take a folder of the first Release of the line,
   unless this is that Release. For a release of 0.2 also take one of the last 0.1 release.

The archive is the run's artifact. The workflow publishes no GitHub Release.

[`scripts/publish-release`](../scripts/publish-release) publishes the archive of a run you choose.

## Bring a 0.1 fix to 0.2

When a fix lands on a `release/0.1.x` branch, branch from the branch of the next 0.2 release, such as
`release/0.2.0`. Merge the 0.1 release branch into yours and open a pull request back. If the fix changes the CLI, merge
that change in `lyracore-cli` too and put the matching commit in `.lyracore-cli-rev`. Check that the
fix works with native rules. After the release, merge any further changes from `main` the same way.

## Ship a release

A release ships from its own branch, such as `release/0.2.0`. You need `gh`, logged in with write access to
the repository, and a checkout of that branch.

1. **Set the version.** Put the new version in five places:
   - the `install.sh` URL under Quickstart in [`README.md`](../README.md)
   - the same URL in [step 1 of the release quickstart](./quickstart-release.md#1-install)
   - the `git clone` command in [Without the installer](./requirements.md#without-the-installer)
   - the `tag=` line in [Updating the checkout](./local-realm.md#updating-the-checkout)
   - the `--version` command in
     [Troubleshooting](./troubleshooting.md#the-installer-cannot-list-the-releases)

   Check how long GitHub keeps the world snapshot that this release imports. Its end date must be in the
   release notes. If the command fails,
   [lock a newer one or accept the date](#lock-a-newer-world-snapshot):

   ```sh
   python3 importer/scripts/check-snapshot-expiry.py --days 60
   ```

   Bring the [release notes](./release-notes-0.2.md) up to date. Each pair of first two version numbers has its
   own page, such as `docs/release-notes-0.3.md` for 0.3.0. A later release of the line, such as 0.3.1, has its
   changes on that page too, and the page must name it. If an Operator must do something for this
   version, add a section to [Updating a Realm](./updating.md). Merge all of it into `release/<version>`.
   The URLs work once step 5 has pushed the tag.
2. **Build.** Run the workflow on the branch, then check that all jobs pass. `lyracore build` writes
   the archive's `licenses/` folder. With `--editor`, which the workflow uses, it then unpacks the
   archive, checks the folder against the locked build inputs, and writes the `.sha256` only if the
   check passes. So the build fails when the folder is incomplete. No separate workflow step does
   this.

   ```sh
   gh workflow run release.yml --ref release/<version> -f version=<version>
   gh run list --workflow release.yml --branch release/<version>
   ```

3. **Test the archive** that the run made. This is the file that players get. Also check the list of
   third-party versions in its `licenses/` folder for security advisories, before each release.
   Then use a Realm that you can throw away, with an imported world and a played Character. Follow [What
   to back up](./quickstart-release.md#what-to-back-up), change the Character, and follow [Restore a
   backup](./quickstart-release.md#restore-a-backup). Level, items, money and position must be as before
   the change. Delete the project folder and restore it from the same archive once more. Do this once with
   `lyracore start` and once with the systemd service.
4. **Do a dry run** with the id of that run:

   ```sh
   git pull
   scripts/publish-release <version> <run id>
   ```

   Before you publish, compare `official_packages_commit` in the archive's `release.json` with `main` of
   `LyraCoreProject/packages`, or with the packages branch that pairs with the release. Step 6 says what
   may differ. An archive cannot be changed after it is published.

   The script downloads the archive to `target/publish-release/` and checks it against its
   `.sha256`, the version and the commit of the run. It writes the text of the Release page from the
   section "What is new in <version>" of the notes page of the line, such as `docs/release-notes-0.2.md`, in your
   checkout. Then it prints the commands that publish. Read the text and the commands. The script refuses a run
   that did not succeed, a tag that exists, and a version without that section.
5. **Publish.** Run the same command with `--yes`. It tags the commit that the run built, pushes the
   tag and creates the GitHub Release with the archive and its `.sha256`. A version with a suffix,
   such as `0.2.0-rc.1`, is published as a prerelease.
6. **Check the Official Packages tag.** If `official_packages_commit` in the archive's `release.json`,
   `main` and the tag `api-v<N>` in `LyraCoreProject/packages` all name the same commit, skip this step.
   `<N>` is the version of the Package API, which is 5 for 0.1 and 0.2.

   Before you merge a paired Packages branch into Packages `main`, check that the Packages still
   build and work with the last 0.1 release. A green push to `main` moves the tag, which Source
   Checkouts of both 0.1 and 0.2 follow. Merge before you move LyraCore's `main`, because its
   `packages` job reads Packages `main`. Then compare the tag with the archive's commit. They must
   match or differ only under `.github/` and in lock files that only tests use:

   ```sh
   # in a checkout of LyraCoreProject/packages
   git diff --stat <official_packages_commit> api-v<N>
   ```

   A Release is not affected: it installs from its own commit.
7. **Update `main`.** Fast-forward `main` of LyraCore to the commit that the tag names, and `main`
   of `lyracore-cli` to the commit in `.lyracore-cli-rev`. GitHub shows the README, the security
   policy and the issue forms from `main`. Then open the README, [`SECURITY.md`](../SECURITY.md) and
   the Discord invite on `main` in a browser that is signed out, and check that the links to them
   work.
8. **Install it** with the README's commands on a machine that has no LyraCore.

The tag starts the workflow again. Its archive is not the one you published, so ignore that run. If
a command fails after the tag is pushed, the script prints the commands that are left. Run those by
hand, because the script refuses the tag from then on.

## After a release

`lyracore update` in a project folder finds the newest full release of its line in the list of GitHub
Releases. It downloads the archive and its `.sha256` from there, so keep both under their names and never
replace an archive. A Realm moves to a later release with the same first two version numbers. From the last
of these, it moves to the next line, such as from 0.1 to 0.2, and the command asks first. A
version with a suffix is a prerelease, and only `lyracore update --prerelease` or `--version` selects
it.

### Keep played Realms

0.3 takes over a Realm of [any 0.2 release](./danger-zones.md#from-02-to-03). The update check makes only a small
Realm without a world, so keep two Realms that somebody played as test input for 0.3:

- **One that 0.2.0 made.** Make it when 0.2.0 ships, and never start it with a later release.
- **One that the last 0.2 release made.** Make it before the work on the update to 0.3 ends.

In each Realm, import the world and enable an Official Package with a spell. Play two Characters until the Realm
has Items, a Character's quests and talents, a hunter's pet, mail with an attachment, an auction, a guild and a
saved raid. One Character knows the spell of the Package. Then stop the Realm and pack the whole project folder
together with the archive of its Release. Put the version into the name.

Keep both with the maintainers and out of the repository. They contain the keys of the Realm, password verifiers
and world data.

## Lock a newer world snapshot

`lyracore import` uses the vMaNGOS snapshot in
[`vmangos.lock`](../importer/scripts/vmangos.lock). It is a GitHub Actions artifact, and GitHub deletes
it 90 days after vMaNGOS built it. A weekly workflow, `world-snapshot-expiry.yml`, fails when fewer than
30 days are left and nobody accepted the end date.

1. List the newest artifacts, with their id, commit, SHA-256 digest and end date:

   ```sh
   gh api 'repos/vmangos/core/actions/artifacts?name=development-sqlite-dump&per_page=20' \
     --jq '.artifacts[] | [.id, .workflow_run.head_sha, .digest, .expires_at] | @tsv'
   ```

2. Download one from `https://nightly.link/vmangos/core/actions/artifacts/<id>.zip`. Compute the SHA-256
   digests of the zip file and of `mangos.sqlite` inside it, and read the highest id and the row count of
   its `migrations` table. Put all values in `vmangos.lock` together.
3. Read what vMaNGOS changed since the old commit. A reworked dungeon or escort can lose a script that
   LyraCore depends on, and the importer does not always report that.
4. Run a full import on a test Realm, then `lyracore import check`. Compare the `World Source findings`
   with those of the old snapshot, and play the content that changed.
5. Update `commit` and `locked_rows` in
   [`vmangos-1dfbc6b.json`](../importer/manifests/vmangos-1dfbc6b.json). Rename the file and its
   `name` for the first seven characters of the commit and update all references. Review any new
   command values and flag masks before adding them. Update the commit and dates in
   [Importing the world](./importing-the-world.md#which-snapshot-it-uses) and the release notes.

If no newer snapshot works with this version, keep the lock and accept its end date. Add this to
`vmangos.lock`, with the end date in UTC, and give the date in the release notes:

```json
"accepted_end": { "date": "YYYY-MM-DD", "reason": "why no newer snapshot works" }
```

The weekly workflow and the check before a release then pass until fewer than 14 days are left. They fail
again for the last two weeks, or when the lock names an artifact with another end date. Remove
`accepted_end` when you lock a newer snapshot.
