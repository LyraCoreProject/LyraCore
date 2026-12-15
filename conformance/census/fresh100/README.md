# Fresh ordinary quest sample

The [seed](seed.txt) is 32 bytes from the system random generator. The [draw](quests.txt) is the first 100 [eligible IDs](eligible.txt) ordered by SHA-256 of the raw seed followed by the four-byte unsigned big-endian ID, with ID as tie-breaker. No replacements. Run `python3 draw.py` to print the order. Passing the path of the pinned SQLite world snapshot also regenerates both frame files.

We used the latest patch at or below 10 for each quest, excluding types 1, 41, 62 and 81 and suggested groups larger than one. This reproduces the 3,286 ordinary candidates in [solo100](../baseline/solo100/README.md). The [exclusion flags](excluded.tsv) overlap. The deliberate set at `9421cca57` contains 209 transactions for 208 distinct quests, including two reward choices for one quest. We also excluded all 100 first draws, 154 quests without a patch 10 creature or gameobject turn-in relation and 75 titles containing the unused marker. This removes 454 distinct IDs before ranking, leaving 2,832.

Reference source is `d9173eca3ea08dd985c52dabbcc826898d1d0b77`, world revision `464179081673cfd240f7ffe7f0daf96bca0b5a70` and [binary and dump pins](../reference.sha256) are unchanged. The Core revision will be designated before replay. This sample measures synthetic solo transactions. It cannot estimate gameplay frequency.

[Reference recordings](recordings.md), [frozen comparison rules](reference-variation.md) and the [offline pack rehearsal](packs.md) document preparation before Core replay.
