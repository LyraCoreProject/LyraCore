# COMBINED15 object practice

Core `3a72df1d59b3c311d331fdf42e442234ef9fa7f4` matched 66 of 82 disclosed cases directly. All 82 completed setup and key readback. The [reports](results.tsv) contain 369 comparator differences and two property violations. The [full list](residuals.tsv) includes every field, packet and projection difference. The frozen first score stands.

No single cause can exceed 20%. Even the union of all 16 cases with differences is 19.5% of the 82 comparisons.

| Cases | Difference | Assessment |
| --- | --- | --- |
| 13891, 104569, 161527, 334, 164781, 85563, 3726, 1733 | Returning CREATE fields differ, including stats, skills, explored areas and inventory links | The [returning login controls](../../diagnostic-bc966a53a.md) found the same differences before the action. The practice packs still omit parts of the returning profile. |
| 3726 | Loot count, receipt and stack size vary together | Compare each count with its own legal range. |
| 176912, 176919 | Damage differs and Core kills the character. Death, aura, health and regeneration packets then diverge. | Both damage rolls fit the spell. The fixture gives Core 945 maximum health versus 2609 on the reference. |
| 175788, 17188, 6907 | Reset retains bit 32 in field 9. Core sends 32 instead of 0, or 36 instead of 4. | Core reapplies spawn flags after deactivation. vMaNGOS GameObject.cpp lines 652–665 restore template flags. |
| 17188, 6907 | The incremental view retains field 19 at 1 while a fresh projection has 0. Object and player updates are split across packets. | The stale activation field is independent of field 9. Both went to the object owner. |
| 181598 | Three extra updates and no destroy packet | The reference spawn has a 25-second delay. The standalone fixture uses zero. See the prior despawn control. |
| 21042, 259 | Inventory fields 536 and 537 arrive in a separate update. On 259 field 1176 also arrives separately at turn-in. | Both raw streams carry the same linked slot and reward. Both refresh before item creation, then send 358, 382 and quest values. |
