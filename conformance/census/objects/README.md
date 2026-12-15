# First replay of 100 GameObjects

See the [final table](final.tsv), [sample 1 report](final.md), [follow-up on 16 draws](followup.md) and [event and summon bindings](bindings.md). The [sample 2 plan](sample2-plan.md) proposes separate scores by recipe.

Core stays at `982657f51b653dde65bbcadd2e6c515fc645ffd7`. The [case order](cases.tsv) and [case definitions](contexts.jsonl) bind each action to a patch 10 template before recording. Each line includes the lowest eligible spawn GUID when present, plus applicable lock, loot or offer rows. Spawn coordinates identify source evidence. Isolated tests move templates into reach. A spawn-specific action still requires its actual script and context.

## Draw

The [frame](eligible.tsv) has 4,064 distinct entries. We used the latest template through patch 10, nonempty names without a standalone “test” word, and at least one spawn active at patch 10. Spellcasters can instead come from summon effects 50 or 104–107 in the first two spell slots. Types 0, 1, 2, 3, 6, 7, 10, 19, 22, 23, 24 and 25 cover the requested interactions. Type 3 splits into herbs, ore and other chests by lock skill types 2 and 3. The 5875 Lock.dbc SHA-256 is `ee245f22f5623d5737d281411bc7df28d9b210fca5937abfe68d04c3223a8a8d`.

Run `python3 draw.py | diff cases.tsv -` here. Each attempt ranks entries by SHA-256 of the [random seed](seed.txt) bytes, attempt number and entry, both integers as four big-endian bytes. Starting at zero, keep the first entire draw whose first 100 cover all 14 recipes. Attempt 1056 qualified. This conditions the quest sampling method on coverage and increases the inclusion probability of rare types. There are no substitutions within the draw. The score describes this sample, not the frequency of player actions.

## Scoring

Apply the [frozen protocol](RULES.md) from `research/parity-samples` at `234716fdd` to each positive action in the case definitions. Use the object loot rows for rolls. Preserve unresolved cases in the denominator, including missing party, event or battleground context. A matching refusal or a template query cannot pass. Save each verified scenario and trace digest before the first comparison. Publish counts by recipe, unchecked roll families, the Wilson interval and bounds separately from the completed-comparison rate.
