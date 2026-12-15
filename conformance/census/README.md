# Ordinary quest census

[Quest results](clusters.md) · [Tier 1 sample on 95341e281](tier1-95341e281.md) · [Work queue](clusters.tsv) · [Trace index](traces.tsv) · [Baseline on 44b43e962](baseline/44b43e962/clusters.md)

The unit is one player accepting a quest, completing it and choosing a reward. Count only repeat-verified Reference Server traces with a quest log update at acceptance, a reward offer at completion and a reward receipt for the right quest. A setup failure, a query or a matched refusal cannot prove a successful transaction.

The first lane covers two reward choices for quest 2158 and 120 candidate deliveries with creature givers and no listed kill, item or previous quest prerequisite. The fixtures use the same schema 3 verbs on each server. The Reference Server adapter uses GM commands. Tier 1 calls debug reducers on a disposable Shard. For deliveries, the runner also supplies the missing quest, giver, relation and level rows from the patch 10 World Source. Tier 1 uses simplified NPC stats and placeholder text. The census loads the reward factions’ initial standings and visibility flags, including Stormwind for both reward choices. It also loads detail emotes and delays for follow-up quests, even when Tier 1 already supplies their templates. Comparing the same traces across revisions reflects changes to both Core and the fixture rows.

Use the [quest type definitions](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/QuestDef.h#L133-L145) and suggested group size for the first split. Keep raids and known coordinated play separate. Review elite, dungeon and PvP content before assigning it. A single-player attempt at a multi-player objective does not qualify. Route encounter work to Swarm B.

## Run on the census machine

Use three dedicated worktrees under `$HOME/.cache/lyracore-scratch/census`. Use `pub` for this branch, `core` for detached unified-gameplay and `wire` for harness revision `46d61732c87048182ae510e374e860f533d19620`. The runner overwrites its own test adapter and launcher in the disposable Core worktree. It leaves the harness pin, scenario catalogue, baselines and Feature Ledger alone.

```sh
cd "$HOME/.cache/lyracore-scratch/census"
export TMPDIR="$PWD"
mkdir -p traces
python3 pub/conformance/census/first.py
python3 pub/conformance/census/ordinary.py
python3 pub/conformance/census/items.py
python3 pub/conformance/census/run.py record --count 8
python3 pub/conformance/census/run.py replay
python3 pub/conformance/census/run.py nightly
```

Use `record` to resume in batches of eight. It only calls the private `argus-record` wrapper. A rejected case leaves an attempt marker keyed by scenario digest. Correct the scenario or inspect the log and remove its marker before retrying. Keep the traces and logs private. Verify case and trace hashes before reuse. Both `replay` and `nightly` use the same Core commit for every batch. Under the replay lock, they reuse the commit in `replay.revision` for three hours before fetching the tip of `origin/implementation/unified-gameplay` again. Include its SHA in the hourly summary. The frozen census baseline contains 41 passes among 133 completed transactions. Four other verified transactions had no replay verdict at that point. The private Tier 1 wrapper copy skips baseline regeneration. The runner loads the generated files directly through Golden Trace validation and uses the Tier 1 transport, comparator and properties.

The score ignores opening traffic, ambient movement, timing differences and offer prose. Gameplay fields, missing replies, extra replies, reward amounts, XP, inventory and quest log changes count. The first transactions have no random reward roll. Compare later random outcomes by legal alternatives before admitting them. Cluster membership is a lead for investigation. One underlying defect may produce several signatures.

`generate.py` also writes an exploratory inventory to scratch. Its broad templates include incomplete attempts and unvalidated expectations. Keep these out of the rate until each family has a verified end-to-end transaction. The inventory lists missing paths separately in `blocked.tsv`.

## Throughput

Use `run.py record --count 120 --pack 3 --lanes 6` for the ordinary queue. Place the private Argus SSH destination in `CENSUS_REMOTE` or the local scratch file `remote-private`. Run `items.py` to generate item turn-ins, then use `run.py record --family collection --count 318 --lanes 6`. Each collection fixture grants the required stacks before acceptance. This checks the transaction, leaving item acquisition untested. Admission staggers recording launches by 35 seconds and requires 8 GiB available on Argus. Recordings yield below 5 GiB to protect the 4 GiB reserve. Replay waits for 6000 MiB before each batch and lets a running compile finish.

Argus caches the disposable Module by Core commit and the test executable by commit and adapter digest. On a cache miss, the runner takes `build.1` then `build.2`, waits for 7 GiB available and builds the missing artifacts. It releases both locks before running the comparisons. Each commit gets one build window. If the build fails, inspect the batch log and the commit’s `.attempt` directory before requesting another window. Cached batches use neither Cargo nor the build locks.

The first three-quest session completed both recordings of 783, 40 and 85 in 116 seconds after admission, about 93 transactions per hour including startup. The first three single-quest batches verified 12 of 24 attempts in about 16 minutes, about 45 per hour. The control measured five seconds for a warm second replay. Queueing and cold builds are extra. These are short observations, not a sustained rate.

The generator selects an Orc for quest givers hostile to the Alliance and a Human otherwise. Packed sessions use the same race, a shared level, one fixture per distinct NPC and separate accept, complete and turn-in checkpoints per quest. The disposable recording adapter shortens the wait before spawning each NPC. It keeps login, teleport, cleanup and repeat checks. A rejected checkpoint isolates its quest. The other members record again in a smaller group. A failure without a checkpoint bisects the group. Each repeat-verified trace copies back during recording. A single login produces one trace, so a rejected login cannot supply verified members. A verified group replaces duplicate individual cases for the same quest. A failure that lacks a quest checkpoint, such as a session property violation, applies to every member. The first login can affect reputation and XP on the next quest.

The recorder assigns each new login a separate location on map 1 and keeps the assignment in scratch under `locations.tsv`. Keep it with the scenario files for resumed recordings. In the first isolation check, the shared location produced combat during quest transactions. Moving the sessions apart allowed all four transactions to repeat successfully. The reference adapter still warned about spawn removal.
