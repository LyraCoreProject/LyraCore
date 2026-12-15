# World AI and script coverage on main, before the parity work

Commit `c60c20315` measured main before the parity work. These counts do not describe the parity branch or the scoring build.

[Omissions by source type](omissions.tsv) covers the entire patch 10 World snapshot at `464179081673cfd240f7ffe7f0daf96bca0b5a70`. This rehearsal uses the full-world creature-ai family from importer `d418f8705ecddfba19adcd1085571b874d1c3e59`. The offline harness saved the dry-run row plan and definition batches. No Realm was started.

There are 8,096 source rows without an emitted parent rule or definition across 357 table and type combinations. Of these, 6,530 belong to rejected definitions and 1,566 are excluded or unlinked. Each line uses the numeric source event type or command ID and its vMaNGOS enum name. Only types with at least one omission appear. The total column covers all World rows of that type, including those emitted.

* Of 6,179 creature AI events, 5,148 appear in the encoded definitions, 721 have unsupported findings and 310 are excluded. Event IDs were matched against the emitted rules and the compatibility manifest.
* AI command rows belong to their source action script. A script counts as emitted if any emitted rule uses it. Otherwise an unsupported caller takes precedence over excluded or absent callers. Shared action scripts count once.
* For the seven relay tables, the table tag occupies the top three bits of the relay ID. Each source group was checked against both the emitted IDs and the manifest. A group with no translated caller counts as unlinked. Other refusals count as unsupported.

Rejection applies to a whole rule or script, including dependencies. A command in a rejected group can be fully supported on its own. These counts describe row coverage, not individual command defects or gameplay verdicts. No entity IDs or sampled membership are needed to interpret the table.
