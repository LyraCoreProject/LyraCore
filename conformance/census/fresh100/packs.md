# Offline source packs

The [pack digests](source-pack-digests.tsv) bind each frozen scenario and both reference captures to a dependency graph and a shared [World plan](full.audit.json). This is a rehearsal at `f9b75550476c6a35d6b902cd06ae17a271953dad`. There are no Core results here.

The dependency graph starts with the scenario, character starting items and spells, reference casts and received items. It follows World links including quest objectives, source and reward items, summoned actors, equipment, spells, triggered effects, objects, AI, scripts, dialogue, conditions and loot. The effective spell data includes template creation by `spell_mod` and slot overrides by `spell_effect_mod`. Every graph edge must have a node. Graph rows are for auditing. They never supply fallback gameplay data.

Each pack references the entire immutable dry-run export by content digest. All 179 table files and the AI, relay and pool batches are shared. This avoids discarding dependencies during extraction. The harness checks table counts against the load plan and rehashes the exported files before binding the packs. A lost or altered export row invalidates setup. An omission by the importer stays absent. The full plan is a source catalogue, and the pack digests alone do not demonstrate that a replay runner has loaded those rows.

The earlier main-branch projection is retired. Before replay, regenerate from the designated scoring revision, verify the scenario and both trace hashes, and check the actual fixture loads against the export. Stop on setup omissions. Keep importer omissions in scope for scoring.

The rehearsal does not establish that the module builds or that a Realm can load the exported rows. A reported duplicate membership for spell 9884 in group 1062 must be checked again on the scoring revision. The packer preserves the original row stream and reports duplicate group memberships separately. It does not deduplicate the import.

The private recording workspace provides `./repack <commit>`. It archives that revision, instruments dry-run serialization, rebuilds the importer and exports and audits all tables on the build host, then regenerates all dependency graphs and binds the 100 packs. Each invocation writes to a new revision-specific directory. It never starts Core. A successful pack check is separate from the opening-state checks required before sending gameplay input.

The [returning-login check](login.md) applies before the first request of every fresh quest.
