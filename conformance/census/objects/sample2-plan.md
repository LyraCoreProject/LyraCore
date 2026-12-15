# Proposed second GameObject sample

Use a stratified draw of **100 fresh entries**. Keep the 14 recipes separate, including herbs, ore and other chests. Exclude every entry in sample 1, even blocked and ineligible draws. The existing frame leaves only one flag. Include it as a single case and label its score descriptive.

Give each of the other 13 recipes seven draws. Allocate the remaining eight draws one each to the eight largest remaining pools, breaking ties by recipe name. No recipe supplies more than eight cases. If a pool shrinks below seven after eligibility review, take the entire pool and distribute unused places to the smallest allocations with remaining capacity, in recipe order.

Use the [sample 2 opening rules](sample2/RULES.md) shared with the spell and creature samples. Wait for the next combined build before drawing or replaying.

Before drawing, freeze the new Core revision, World source, eligibility rules and frame. Use a new random seed. Review trigger, client and instance requirements by recipe. Publish the seed and rank each eligible entry within its recipe by SHA-256 of the seed, recipe and decimal entry separated by tabs. Freeze the selected entries, action, required dependencies, completion checks and allowed roll branches before recording. Keep blocked draws. Never replace them with easier entries.

Report each recipe’s passes, mismatches, blocked and ineligible counts. Show both passes per draw and passes per completed comparison, with coverage and intervals for the small samples. List unchecked random rates. Use the unweighted mean of the 14 per-draw pass shares as the headline. Report the range if every unresolved draw passed or failed. A separate estimate weighted by remaining frame sizes answers a different question about the distribution of entries. Neither measure estimates player traffic.

No seed or cases have been selected.
