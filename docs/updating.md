# Updating a Realm

This page has the steps that one version needs and another does not. [Update the
Realm](./quickstart-release.md#update-the-realm) explains `lyracore update` itself.

0.2 is not out yet. When it is, `lyracore update` moves the Realm to the last 0.1 release first and then
offers 0.2. It asks before it moves the Realm to 0.2, and the Realm keeps its database. Read the release
notes of 0.2 before you agree. Until then, `lyracore start` still starts your 0.1 Realm.

If you skip versions, read each section between your version and the new one. `lyracore --version` in the
project folder shows the version that the Realm runs.

## From 0.1.1 to 0.1.2

Accounts, Characters, Packages, World Editor edits and the imported world stay. Follow [Update the
Realm](./quickstart-release.md#update-the-realm).

The HTTP port now answers only the Operator. `lyracore` commands send the Operator's token themselves. If a
program of your own uses the port, it must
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

1. [Install 0.1.1](./quickstart-release.md#1-install). The Realm can stay up.
2. If a systemd service runs the Realm, follow [Replace the service from
   0.1.0](./quickstart-release.md#replace-the-service-from-010) and go to step 4. The old service still
   works, but it does not restart a Realm that crashes.
3. In the project folder, run:

   ```bash
   lyracore update
   ```

4. Log in and check your Characters.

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

### Going back

The update keeps a copy of the data from before it. To return to 0.1.0, you must [restore that
copy](./native-operations.md#going-back-to-010). Everything that players did after the update is then lost.
