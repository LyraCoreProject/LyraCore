# Disclosed quest practice on COMBINED36

All 100 sample 3 quests reached a reward receipt. Counting login and actions, 80 passed, 12 differed and 8 remain unresolved. Actions alone gave 82 passes, 10 differences and 8 unresolved. The published COMBINED18 action-only score stays 68/32. Of those 68 passes, 64 still passed both checks. Two lost the first gathering rank at login, one had a tied script sequence interrupted by an update and one differed in the preceding reward order. Sixteen of the original 32 misses now pass.

[Results](results.tsv) use P for pass, M for a confirmed difference and U for unresolved. U earns no credit. First attempts before [setup repairs](setups.tsv) would give 78/15/7 including login. Original raw captures remain archived. No fresh result replaces the historical score.

## Reproduction

- Server 6f68db09ef70fd32311d83446c3424a1f4d3aed1, fixture Wasm SHA-256 fad12d8631a61f1f6553e7a0977427e45175fcb5c0211584cefb1d0feaac22d2. The World data is unchanged from 36d2e43733f29b24dea691039198698ed9178ce7.
- Reference d9173eca3ea08dd985c52dabbcc826898d1d0b77, data 464179081673cfd240f7ffe7f0daf96bca0b5a70. Seven mapped cases used new pairs and private copies of a stopped navigation base with 254 tiles, SHA-256 bb3105c97d676fcbf1bf494519c1ef3a55e4ae816da4ddc00304cb5a7bc48860. This certifies the tile set. Local polygon and collision-floor availability need separate checks. Original pairs retained elsewhere.
- Fresh packs use dependency expansion, key readback, restored skills, energy and reputation, item lifetimes, criterion-specific conditions and mapped terrain. The first client packet confirms the active mover by GUID. [Evidence](evidence.tsv) includes the two decoded reference hashes, raw Core capture, opening, action stream, pre-input state, uncompressed seed and expected readback manifest. Source gaps are dependency references absent from the importer, not a count of failed key checks. Coverage cannot prove there is no missing link.
- Shared opening, movement and tied-script checks from 129446bec compare both references and Core. Inconclusive combat branches or unbound ambient movement cannot earn a pass. Zero passes rely on the tied-command permutation rule. In both disputed cases, a player field 199 update splits the commands on Core. Reference order varies by script. Numeric item identities use their CREATE and inventory bindings. Duration phase and legal reputation or creature rolls are identified in the rows.

## Diagnostic only

Changing just the four gathering chain rows to the revised export from 6ff8becc9 restored 2366 and 11993 together in both affected books. Both openings then agreed with both references. The chain file SHA-256 was eb0bb7ab208bac9d8eee554f9a1b320115b703dd5bce3c371991e80a2febe2ac. The raw book successor file stayed at 6d3fbd85d25bcc34aa39294e0ce4a7391f31fee4c8e1cb759acc7533f03871fb. These two checks are excluded from the figures above.
