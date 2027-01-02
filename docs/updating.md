# Updating a Realm

This page has the steps that one version needs and another does not. [Update the
Realm](./quickstart-release.md#update-the-realm) explains `lyracore update` itself.

If you skip versions, read each section between your version and the new one. `lyracore --version` in the
project folder shows the version that the Realm runs.

## From 0.1 to 0.2

In 0.1, the game rules ran as WebAssembly inside the database. In 0.2 they are a native library, which makes
the server faster. So the update puts new rules into the database of your Realm. The database itself stays.

**The Realm keeps** its Accounts, Characters, mail, auctions and dungeon progress. It also keeps the imported
world, the World Editor edits, the Packages and their settings. You need no new import and no new client.

**The update is one way.** 0.1 cannot open the database after the update. The only way back is the copy that
the update makes, and [it does not have what players did after the update](#going-back).

### Before you begin

1. Read the [release notes of 0.2](./release-notes-0.2.md).
2. Run `lyracore --version` in the project folder. 0.2 takes over a Realm from 0.1.2 on. If the version is
   lower, run `lyracore update` once. It moves the Realm to the last 0.1 release and stops there. From 0.1.0,
   [install the newest Release](./quickstart-release.md#1-install) first, because 0.1.0 cannot download one.
3. [Get your Packages ready](#get-the-packages-ready).
4. Check that the machine has enough [disk and memory](#what-the-update-needs).
5. If you have no recent backup, [make one](./quickstart-release.md#what-to-back-up). The copy of the update
   is on the same disk as the Realm.

Two kinds of Realm need another way:

- **A Realm in a [Source Checkout](#a-realm-in-a-source-checkout).** `lyracore update` does not move it.
- **A Realm that runs a Custom Release.** Read [A Custom Release](#a-custom-release) first.

### Update

**Keep players out until the update finishes.** They can log in while the update applies Packages
and checks the world. If the update puts the copy back, they lose what they did since then.

1. In the project folder, run:

   ```bash
   lyracore update
   ```

2. The command names 0.2 and asks. Type `yes`. It then downloads 0.2 and moves the Realm. In a script, pass
   `--yes`.
3. Check that `lyracore --version` prints 0.2.
4. If the Realm was stopped before the update, start it with `lyracore start`. Log in and check your
   Characters.
5. Get the 0.2 versions of your Official Packages, as [the next section](#get-the-packages-ready) says.

If a [service](./quickstart-release.md#keep-the-realm-running) runs the Realm, the update prints three commands
and stops. Run those. The update leaves the service file as it is. To use the new restart limit,
[change the service from 0.1.1 or 0.1.2](./quickstart-release.md#change-the-service-from-011-or-012).

The update takes these steps:

1. It stops the Realm, which saves every Character.
2. It tries the new rules on every Shard and saves nothing. If a Shard refuses them, the update
   restarts 0.1 only if the Realm was running. If you refuse to go on with a
   [damaged log](#the-update-says-that-a-log-is-damaged), the Realm stays stopped.
3. It copies the data and the keys to `.lyracore/backups/`.
4. It puts the new rules into the database and starts the Realm with 0.2.
5. It applies your Packages again and checks the imported world.

If step 4 or 5 fails, the update tries to put the copy back. It restarts 0.1 only if the Realm was running.

After a power cut or another interruption, run `lyracore update` again. If the Realm is stopped afterwards,
start it with `lyracore start`. Once 0.2 could have let players
in, the update keeps the current data even if a Package or the world check fails. Follow the
[recovery steps](./quickstart-release.md#update-the-realm).

### Get the Packages ready

A Package without Rust that works on 0.1.2 also works on 0.2. The Package API has the same version, and
TypeScript, spell changes and Lua script files build as before. The update applies the enabled Packages. If
one of them fails there, the update goes back to 0.1. So bring the Packages up to date first:

1. While the Realm still runs 0.1, get the newest version of each Package that came from a Git URL, and
   apply it:

   ```bash
   lyracore packages update
   lyracore packages apply
   ```

   0.1 refuses to update a Package after its first `packages apply`, and says that the folder no longer matches
   what was installed. If you did not edit it, leave it as it is. 0.2 can update it in step 4.

   `packages update` does not fetch a Package that you added from a folder. To replace it, run
   `lyracore packages disable NAME`, `lyracore packages remove NAME` and `lyracore packages add FOLDER`.
2. If a Package has no version that works with 0.2, disable it before the update. Its folder moves to
   `.lyracore/packages-disabled/`:

   ```bash
   lyracore packages disable NAME
   lyracore packages apply
   ```

3. Update the Realm to 0.2.
4. Run the two commands of step 1 again. A Release installs an Official Package in the version that it was
   tested with, so only 0.2 can fetch the version for 0.2.
5. If you disabled a Package, run `lyracore packages enable NAME` and `lyracore packages apply` when it has a
   version for 0.2.

**A Package with Rust** is a part of the rules. The Official Release does not have it, so you need a Custom
Release of 0.2 with this Package.

### A Custom Release

Your 0.1 Realm runs a Custom Release if you or somebody else made that Release with `lyracore build`. If a
Package of it has tables with rows, the Official Release of 0.2 refuses the Realm. Then you need a Custom
Release of 0.2 with the same Packages.

**The version of your 0.1 Release decides whether the Realm can move.** `lyracore --version` in the project
folder shows it:

- **It starts with `custom-`.** In 0.1, the build used this name if you gave no version. The name has no
  Release Line, so `lyracore update` cannot move the Realm. In 0.2, the build requires `--version`.
- **It is a test build before 0.1.0**, such as `0.1.0-rc.1`. No later Release can update this Realm.
- **It is at least 0.1.0 but below 0.1.2.** Build the last 0.1 release with the same Packages, and
  move the Realm to it. Use the steps below with a version such as `0.1.2+myname`.
- **It is 0.1.2 or higher.** Go on with the steps below.

1. Make a [Source Checkout](./quickstart-source.md) of 0.2, and add the 0.2 versions of your Rust Packages to
   it.
2. Build a Custom Release. Use the version of the checkout, a plus sign and a name of your own.
   For a checkout of 0.2.0, run

   ```bash
   lyracore build --version 0.2.0+myname
   ```

   `lyracore update` treats `0.2.0+myname` as `0.2.0` when it compares versions. A later Release
   such as `0.2.1+myname` can update this Realm. Avoid `0.2.0-custom.1`. It is a test build before
   the 0.2 line, so no later Release can update its Realm.

3. On the machine of the Realm, unpack the archive beside the other Releases. The commands are for Linux
   x86_64:

   ```bash
   sha256sum -c lyracore-0.2.0+myname-linux-x86_64.tar.gz.sha256
   tar -xzf lyracore-0.2.0+myname-linux-x86_64.tar.gz -C ~/.local/share/lyracore/releases
   ```

   If you set `LYRACORE_HOME` when you installed, use `$LYRACORE_HOME/releases`. If you installed by hand, use
   the folder that holds the folder of your present Release.

4. In the project folder, name this Release in the update:

   ```bash
   lyracore update --version 0.2.0+myname
   ```

If your Realm needs Rust Packages, always give `--version` to select a Release that includes them.
Otherwise, `lyracore update` can select an Official Release that lacks your Packages.

### A Realm in a Source Checkout

There is no command that moves the Realm of a Source Checkout from 0.1 to 0.2. If you check out 0.2 there,
`lyracore dev up` stops with `this Realm still has the rules of LyraCore 0.1 and must be converted first`. The
data does not change. Check out your 0.1 tag again, and the Realm starts as before.

Keep the 0.1 checkout for that Realm. For 0.2, clone LyraCore into another folder and make a new Realm there.

### What the update needs

- **Free disk:** the size of the data plus 2 GiB, because the update keeps a copy. With less, it refuses
  before it stops the Realm. On Btrfs and XFS the copy takes almost no space, so 2 GiB are enough. In the
  project folder, these commands show the size of the data and the free disk:

  ```bash
  du -sh .lyracore/native-data
  df -h .
  ```

- **Free memory:** about as much as 0.1 takes for a start with the same data. With the full world, the update
  needs up to 2.5 GB. If it goes back, the start of 0.1 needs up to 3.5 GB.

We measured a Realm with 2.1 GiB of data and 3.5 million rows on a server with four processors. It was down
for 23 seconds, half of that for the copy. The update took 2.3 GiB of disk and 2 GiB of memory.

To see every step and the free disk before you update, [install 0.2](./quickstart-release.md#1-install). The
Realm stays up and goes on with 0.1. Then run `lyracore update --check` in the project folder. If 0.2 is not
installed, that command only says that 0.2 is out.

### What stops the update

#### The update names tables with rows

0.2 does not have these tables, and it does not delete rows by itself. The update leaves the data alone
and restarts 0.1 only if the Realm was running. The tables belong to a Package that your 0.1 Release
has and 0.2 does not. Move to a
[Custom Release](#a-custom-release) of 0.2 that has this Package.

#### The update says that a log is damaged

A place in the log of a Shard is damaged, by the disk or by a power cut. 0.1 and 0.2 both read the log only up
to that place, so the changes after it are lost. The update asks before it goes on. If you do not answer
`yes`, or if there is no terminal, nothing is updated and the Realm stays stopped, because a start writes to
the damaged data. The `--yes` that you give to 0.1 does not answer this question.

1. Copy the data first. The update has not made a copy yet. The message has this command with your paths:

   ```sh
   cp -a .lyracore/native-data native-data-damaged
   ```

2. If you have [a backup](./quickstart-release.md#restore-a-backup), look there for the lost changes.
3. To go on without them, run `lyracore update` again in a terminal and answer `yes`. To keep 0.1, run
   `lyracore start`.

After a crash or a power cut, the last write often lacks its end. That is no damage, and the update does not
ask. It can then say that a log file has only the start of its first save. The Host renames that file, and nothing
else is lost.

### What cannot move

- **A 0.2 Realm that is already in play cannot take in old Characters.** The update moves a whole 0.1 Realm.
  It cannot add the Characters of a 0.1 Realm to another Realm. So do not start a new 0.2 Realm for your
  players if you want to keep their old Characters. Update the old Realm.
- **A split Realm is not tested.** A Realm has one Shard. Split Realms were not supported in 0.1, and their
  move to 0.2 is not tested. `lyracore update` does not refuse one: it converts every Shard and keeps the
  rows, but it repairs only the Shard `lyracore`. Do not update a split Realm that has players.
- **A Realm from before 0.1.0** cannot move to any release.

### Going back

**Going back loses all progress since the update.** The copy is from the moment before it. Levels, Items,
money, mail and new Characters from after the update are gone. No tool brings them into 0.1.

Follow [Go back to the copy](#go-back-to-the-copy). The copy holds no Packages. If you updated a Package after
the move to 0.2, get its version for 0.1 again.

### Delete the copy

Keep the copy until you have played on 0.2 and are sure that you do not want to go back. The next successful
update replaces it. To free the disk earlier, run this in the project folder:

```bash
rm -r .lyracore/backups/previous
```

If an update failed before, its data is in `.lyracore/backups/failed/`, `failed-2/` and so on. No update deletes
these folders. You can delete them if you do not need what is in them.

When no project folder runs 0.1 any more, you can also delete its folder in `~/.local/share/lyracore/releases`.

## From 0.1.1 to 0.1.2

Accounts, Characters, Packages, World Editor edits and the imported world stay. Follow [Update the
Realm](./quickstart-release.md#update-the-realm).

The HTTP port now requires the Operator's token for [most requests](../SECURITY.md). `lyracore` commands
send it themselves. If a program of your own reads or changes game data through the port, it must
[send the token too](./troubleshooting.md#a-command-says-only-the-operator-may-use-this-port).

### You run the Host from your own service

This concerns you only if your service starts the Host itself, and not `lyracore start`. In 0.1.0 and 0.1.1
the Host also ran without `LYRACORE_NATIVE_OPERATOR_TOKEN`. Now such a Host refuses everyone on the HTTP
port, you included. Before you start the new Host:

1. Put the token that published the Realm in a file that only the Host's user can read. It is the value of
   `spacetimedb_token` in your publisher configuration, such as `.lyracore/native-cli.toml`, without the
   quotes. If the variable is already set, check that its file holds this token.
2. Set `LYRACORE_NATIVE_OPERATOR_TOKEN` to the full path of that file in the service.

**Write the file first.** If the variable names a file that does not exist, the Host makes a new Operator,
who does not own the Realm, and refuses your token. If that happened, stop the Host, put the right token in
the file and start the Host again.

### Optional: import again for pets in cities

In Stormwind, Orgrimmar and some other places, pets and creatures plan their routes on the streets only
after a new import. The old world data still works, and pets then run into walls as before. The steps, and
what a new import removes, are the same as [for 0.1.1](#optional-import-again).

## From 0.1.0 to 0.1.1

Accounts, Characters, Packages, World Editor edits and the imported world stay.

1. [Download the installer](./quickstart-release.md#1-install) and run
   `sh install.sh --release --version 0.1.1`. The Realm can stay up.
2. If a systemd service runs the Realm, stop it with `systemctl --user stop lyracore`.
3. In the project folder, run `lyracore update --version 0.1.1`.
4. If you stopped the service, follow steps 3 and 4 of
   [Replace the service from 0.1.0](./quickstart-release.md#replace-the-service-from-010).
5. Log in and check your Characters.

### Only if this applies to you

- **An escort does not start.** In Wailing Caverns or Gnomeregan, you talk to the creature of the last
  escort and nothing happens. [Import the world
  again](./importing-the-world.md#an-escort-in-wailing-caverns-or-gnomeregan-does-not-start).
- **A script sets passwords with `lyracore account create`.** That command now refuses a name that exists.
  Use `lyracore account password NAME`.
- **You want the newest vMaNGOS snapshot.** `lyracore import` now takes a tested snapshot. Add `--latest`
  for the newest one.

### Optional: import again

The old world data still works. After a new import, creatures plan their routes around the true position
of leaning trees, rocks and buildings.

The collision data also gets about 690 MB smaller, but do not import again only to save memory. In our
test the Host used 2.7 GB before a second import and 2.6 GB after it, also after two restarts. A Realm that
0.1.1 imported first used 1.9 GB.

**A new import removes World Editor edits** to spawns, patrols, objects and imported creatures, items and
spells. Read [What it replaces](./importing-the-world.md#what-it-replaces) first. Then:

1. [Turn collision off](./importing-the-world.md#importing-again-or-refreshing).
2. Run `lyracore import`.
3. Turn collision on again, with the command that the import prints. If your Realm uses Navigation
   Coverage, also run the commands that the import prints for it.
4. If you use Packages that change imported spells, run `lyracore packages apply`.

### Going back to 0.1.0

The update keeps a copy of the data from before it. To return to 0.1.0, [go back to the
copy](#go-back-to-the-copy). Everything that players did after the update is then lost.

## Go back to the copy

Every update that succeeds leaves a copy of the data from before it in `.lyracore/backups/previous/`. The next
one replaces it. Without that copy, or a [backup of your own](./quickstart-release.md#restore-a-backup), there is
no way back.

**This gives up everything that players did since the update.**

If the last update did not finish, do not use these steps. `lyracore update --check` prints the right ones.

1. Check that the earlier Release is still installed. `cat .lyracore/backups/previous/project.json` names it,
   and `ls ~/.local/share/lyracore/releases` lists the installed ones. If you set `LYRACORE_HOME` when you
   installed, look in `$LYRACORE_HOME/releases`. If you installed by hand, look beside the folder of your present
   Release. If it is gone, install it again with
   `sh install.sh --release --version <version>`.
2. In the project folder, stop the Realm. For a service, run `systemctl --user stop lyracore` first.

   ```bash
   lyracore stop
   lyracore status
   ```

   Go on when `lyracore status` shows that nothing runs.
3. Paste all of this into `bash` or `zsh`, in the project folder. It moves the present data to a new folder
   `.lyracore/backups/given-up-…` and moves the copy back.

   ```bash
   (
     set -e
     cd .lyracore/backups/previous
     if [ ! -e native-data ] && [ ! -e project.json ]; then echo "There is no copy here. Nothing changed."; exit 1; fi
     away=$(mktemp -d ../given-up-XXXXXX)
     for part in native-data native-jwt native-owner-token; do
       if [ -e "$part" ]; then
         if [ -e "../../$part" ]; then mv "../../$part" "$away/"; fi
         mv "$part" ../../
       fi
     done
     if [ -e project.json ]; then mv project.json ../../; fi
     echo "The data from before the update is back."
   )
   ```

4. Go on only if the last line says that the data is back. If not, the commands stopped at the first error.
   Solve that, then paste them again.
5. Start the Realm as before the update, with `lyracore start` or `systemctl --user start lyracore`. It runs the
   earlier Release, because the project folder names it again.
6. Check `lyracore --version`, log in and look at your Characters. Then you can delete the `given-up-…` folder.
