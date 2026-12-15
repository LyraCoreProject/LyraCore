# Object practice on COMBINED29

Core `f45cf8b526e8602d51b41b5406a81206b03a8ccf` used the shared Wasm `b795a93145c3bfbbc52032677db52db524e36ff7c51cb54ff056c3f7feef8fe5` and COMBINED26 World. All 82 reports passed setup, key readback and property checks. All 82 saved candidate packets.

The comparator matched 67. Of those, 66 met the timing bounds. Of the 66 that matched COMBINED16, [65 met the timing bounds](timing.tsv) on this build. Door 176562 reset at 4,250 ms, above the 4,200 ms observation limit. Case 175788 now matches. The original scores remain frozen.

The [per-case results](summary.tsv) and [signatures](signatures.tsv) separate these 15 comparator differences.

* Eight returning player CREATEs differ in fields 16, 129, 154 and skill slots. The practice setup lacked starting spell data. These are pending fixture verification.
* Two fissures lack 678 and 304 after damage. The health updates also diverge.
* Two quest acceptances split inventory fields 536 and 537 before 358 and 382. One turn-in also splits 1176. Both refresh before item CREATE on both servers.
* Two uses split quest credit from object state and send it before 588. Another sends activation before the child cast and adds two field 190 updates.
