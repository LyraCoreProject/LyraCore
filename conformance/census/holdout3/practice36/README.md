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

## Previously missed quests

Sample 1 had 15 passes, 7 differences and 6 unresolved out of the 28 selected cases. Sample 2 had 13 passes, 8 differences and 9 unresolved out of 30. These are selected practice subsets. They do not estimate the pass rates of the original samples. One of the 58 ended in escort failure without reward. The other 57 reached a receipt. For the older raw spell effect logs we decoded packed caster, spell, effect type and target entries on the wire when the generic decoder did not handle opcode 588.

These runs predate the new ground controls. Combat on a pad with no terrain can change branches when navigation is present elsewhere on the same map. Also, matching the navigation tile set alone does not supply collision floors. A probe at the two initial endpoints for 995 found polygon data in cell 4319412736 but no VMAP generation on map 1. Treat observed movement, engagement and evade differences as setup-sensitive until rechecked. The table records packet differences and unresolved evidence, without attributing every observation to a gameplay defect.

## Staging diagnostic

We separately restored opening positions, facing, level-dependent stats and active straight paths from the first reference on the eight unresolved sample 3 cases. We checked 79 bound creature rows before login. Health 100/100 on ordinary creatures is a percentage under Object.cpp 837–850. Restore full health from the level row, never as a literal 100. Twenty-two active paths in three cases were restored with their elapsed times and read back. Core sent a stationary CREATE plus a separate 221 instead of the embedded spline. Four combat sequences matched neither reference. Two additional comparisons had different actors, casts or despawns. The other two matched both combat signatures but still need independent movement and timer evidence. Untimed opening moves, post-walk pause, private cooldowns and random number state cannot be recovered exactly from those packets. No diagnostic replaces a scored comparison.
