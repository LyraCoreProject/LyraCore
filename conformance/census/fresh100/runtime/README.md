# Fresh quest runtime evidence

The scoring revision is `bc966a53a535e0057108069ecff39aed8a6cd3d0`. Its shared Wasm is 33,347,025 bytes with SHA-256 `8a4673e577ae5003eac690b447a9b5a552c7875e3070d1895679c85ff159435a`. The build enabled `conformance_test_fixture`. Its gated entry reducer and projection tables were present at runtime. [Import hashes](import.json) and [pack hashes](packs.tsv) supersede the rehearsal for this run.

## Initial setup checks

Each case starts with a separate disposable database. The [loader attempts](loader.tsv) stopped before login. The corrected loader uses the importer's first-batch ownership rules, sends the relay catalogue as a single unit and includes its template and aura dependencies. The [initial run](initial.tsv) attempted all 100 returning logins. It captured 93 complete opening windows. Three single-stack checks rejected split grants, three objective checks used the wrong inventory for prerequisite quests, and one staged log lacked the reference reputation grant. These seven stops and the additional differences found on inspection require another opening check. None of these attempts sent quest input or contributed a score.

Every digest is SHA-256 of the original bytes. The loaded digest covers the exact per-case row stream projected from the common import. The connected and before-input digests cover the separate database readbacks specified by the [login protocol](../login.md). The opening digest covers decoded login packets and fixture bindings. The final column identifies each test log. A dash means that the check stopped before producing that artifact.
