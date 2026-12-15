# GameObject sample 1

On Core `982657f51b653dde65bbcadd2e6c515fc645ffd7`, **6 of 82 completed comparisons passed (7.3%)**. Of all 100 draws, 6 passed, 76 differed, 3 were ineligible and 15 were blocked. No passes depend on an unchecked random rate. The 57 chair failures all have an independent ordering difference.

The confirmed share was 6% of draws (approximate 95% Wilson interval 2.8–12.5%). The frozen protocol keeps all 18 draws without a comparison in the denominator, giving bounds of 6–24%. Conditioning the draw on recipe coverage limits the interpretation of the interval. This measures selected entries, with no weighting for player traffic.

| Recipe | Pass | Mismatch | Ineligible | Blocked |
| --- | ---: | ---: | ---: | ---: |
| button | 1 | 1 | 0 | 3 |
| chair | 0 | 57 | 0 | 0 |
| chest | 0 | 6 | 0 | 1 |
| door | 2 | 1 | 0 | 0 |
| fishing | 0 | 0 | 0 | 1 |
| flag | 0 | 0 | 0 | 1 |
| goober | 0 | 3 | 0 | 2 |
| herb | 0 | 2 | 0 | 0 |
| mailbox | 1 | 0 | 0 | 0 |
| ore | 0 | 1 | 0 | 0 |
| questgiver | 1 | 3 | 1 | 3 |
| spellcaster | 0 | 0 | 0 | 1 |
| stone | 1 | 0 | 0 | 0 |
| trap | 0 | 2 | 2 | 3 |
| **Total** | **6** | **76** | **3** | **15** |

[Final table with one reason per draw](final.tsv) · [Earlier results](results.tsv) · [Barrel evidence](followup.md) · [Chair review](review.md)

## Final attempts

The barrel adds the 76th mismatch. The other 15 open draws are blocked. Where an earlier partial recording exists, the table retains its digest. The last attempt used the original action and a separate setup. The private driver now binds the actual Onyxia head and ritual candle spawns. The reference build passed 24 spell tests and two ritual tests.

Five blocked draws have partial recordings. Ten have no verified trace. Of the 15, two stopped at the client-count check, six stopped during setup or the first observation and seven produced disagreeing takes.

Thirteen draws could use one client. Before a usable pair, the fixture rejected a reserved name on three setups and unused inventory or clock declarations on four. The corrected setups used a different name and retained only applicable declarations. No failed pair was rerolled. On the Onyxia head, the reward assertion looked for a quest entry in reputation packet 292. That assertion cannot establish a failed reward. The independent activation check also missed its expected value. None of these setup observations counts against Core.

The party portal and Warsong Gulch failed the client-count check before recording. The corrected party transfer needs two clients and the checked battleground recipe needs eight. The run allowed one.

## Diagnostic replay

From the census checkout on the recording machine, run `python3 pub/conformance/census/objects/diagnose.py COMMIT` with the full combined Core SHA. It uses that machine’s private adapters, World data and verified traces. It writes a new directory under `objects/`, leaving this sample intact.

The runner checks all 87 entries with traces. It currently admits 82 and lists the five partial recordings in `inventory.tsv`. These lack spawn or event scripts. Argus builds through the shared queue. Chairs finish their opening cinematic before the action. The results include raw reports, `summary.tsv` and `order.json`. For both quest givers, the reference order is object refresh, item CREATE, 358, 382, player quest update. Check the refresh before the item separately from its presence. The [next sample](sample2-plan.md) remains a proposal.
