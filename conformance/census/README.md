# Ordinary quest census

[Results](clusters.md) · [Work queue](clusters.tsv) · [Trace index](traces.tsv)

The unit is one player accepting a quest, completing it and choosing a reward. Count only repeat-verified Reference Server traces with a quest log update at acceptance, a reward offer at completion and a reward receipt for the right quest. A setup failure, a query or a matched refusal cannot prove a successful transaction.

The first lane covers two reward choices for quest 2158 and 120 candidate deliveries with creature givers and no listed kill, item or previous quest prerequisite. The fixtures use the same schema 3 verbs on each server. The Reference Server adapter uses GM commands. Tier 1 calls debug reducers on a disposable Shard. For deliveries, the runner also supplies the missing quest, giver, relation and level rows from the patch 10 World Source. Tier 1 uses simplified NPC stats and placeholder text. Check the seed before attributing a difference to Core.

Use the [quest type definitions](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/QuestDef.h#L133-L145) and suggested group size for the first split. Keep raids and known coordinated play separate. Review elite, dungeon and PvP content before assigning it. A single-player attempt at a multi-player objective does not qualify. Route encounter work to Swarm B.

## Run on the census machine

Use three dedicated worktrees under `$HOME/.cache/lyracore-scratch/census`. Use `pub` for this branch, `core` for detached unified-gameplay and `wire` for harness revision `46d61732c87048182ae510e374e860f533d19620`. The runner overwrites its own test adapter and launcher in the disposable Core worktree. It leaves the harness pin, scenario catalogue, baselines and Feature Ledger alone.

```sh
cd "$HOME/.cache/lyracore-scratch/census"
export TMPDIR="$PWD"
mkdir -p traces
python3 pub/conformance/census/first.py
python3 pub/conformance/census/ordinary.py
python3 pub/conformance/census/run.py record --count 8
python3 pub/conformance/census/run.py replay
python3 pub/conformance/census/run.py nightly
```

Use `record` to resume in batches of eight. It only calls the private `argus-record` wrapper. A rejected case leaves an attempt marker keyed by scenario digest. Correct the scenario or inspect the log and remove its marker before retrying. Keep the traces and logs private. Verify case and trace hashes before reuse. Use `nightly` to fetch the latest unified-gameplay revision and replay on Argus in one slot. The private Tier 1 wrapper copy skips baseline regeneration. The runner loads the generated files directly through Golden Trace validation and uses the Tier 1 transport, comparator and properties.

The score ignores opening traffic, ambient movement, timing differences and offer prose. Gameplay fields, missing replies, extra replies, reward amounts, XP, inventory and quest log changes count. The first transactions have no random reward roll. Compare later random outcomes by legal alternatives before admitting them. Cluster membership is a lead for investigation. One underlying defect may produce several signatures.

`generate.py` also writes an exploratory inventory to scratch. Its broad templates include incomplete attempts and unvalidated expectations. Keep these out of the rate until each family has a verified end-to-end transaction. The inventory lists missing paths separately in `blocked.tsv`.
