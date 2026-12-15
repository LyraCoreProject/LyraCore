# World AI and script coverage on the parity branch

The [table by source type](omissions.tsv) covers 21,817 rows in 12 World tables. The dry run emitted rules or definitions covering 21,095 rows. Of the remaining 722 rows, 706 follow AI selection rules and 16 have no active starter. **No unsupported rows or mistaken exclusions were identified.** This checks import coverage only. It says nothing about execution of the emitted instructions.

The full World export used importer `f9b75550476c6a35d6b902cd06ae17a271953dad` and World `464179081673cfd240f7ffe7f0daf96bca0b5a70` at patch 10, build 5875. The offline harness saved the importer's dry-run rows and encoded batches. It checked 2,525,929 rows in 179 tables against the load plan, matched 5,861 encoded event IDs against 6,179 source events and reconciled all 2,364 emitted relay IDs with the compatibility manifest. No Realm was started.

The numeric ID is the vMaNGOS event type or script command from `CreatureEventAI.h` or `ScriptCommands.h` at `d9173eca3ea08dd985c52dabbcc826898d1d0b77`. Each line includes every World row of that type. Only types with omissions appear. Shared scripts count once per source row, regardless of how many callers refer to them.

## AI selection

The manifest reports 318 excluded events and zero dropped rules. It gives an aggregate exclusion count. The reason labels come from applying the selection checks in `importer/src/eventai_vmangos.rs` lines 1153–1162 to those event IDs.

* The active template selects no EventAI for 310 events and their 380 command rows. Of the events, 308 have an empty AI name and two select TotemAI.
* Named AI takes precedence over EventAI for eight events and their eight command rows.
* A command counts as covered whenever any emitted event uses its action script. No command was left without a source caller.

## Dead data

The manifest reports six generic rows with `no-translated-event-starts-script` and ten other rows with `no-imported-row-starts-script`. The source check follows callers back to active World records. A reference from another dead script alone cannot activate a row.

* One quest starter was replaced at patch 5. Its summon was the sole caller of the generic script that started a map event. The event's two callbacks had no other callers. This accounts for all six generic rows.
* Eight gossip rows still have menu options. The 30 object templates that used those menus changed type at patch 7 and no longer name a menu. No active creature, object, submenu or menu assignment starts that chain.
* One spell script lost its effect 77 starter in build 4878. The selected template and effective spell modifications supply no such effect at build 5875.

All ten relay tables were checked using the table tags in `crates/lyracore-shared/src/eventai.rs`. The two starter checks for spells use the effective templates after applying `spell_mod` and `spell_effect_mod`. The counts are specific to this revision and will need a fresh export for any scoring revision.
