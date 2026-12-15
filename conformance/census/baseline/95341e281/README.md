# Tier 1 measurements on 95341e281

[The 95 generated baselines](measured-95.json) preserve the two Argus batches on Core `95341e2810d132b0c11ac9952281d51f8a55d29d` and harness `dc846e1489e94487084000d8e893c35abc3118c4`. Of 100 scenarios, 70 matched exactly, nine had only data differences and 16 had rule differences.

Five scenarios lacked usable baselines. Property checks failed for rear_offhand_swing, skill_unlearning and world_loot. The door projection probe failed for bank_slot_purchase. The 600-second limit interrupted white_melee_outcomes. All five passed on 9ce070d16, including a 1,058-second run of white_melee_outcomes.

Commit 1263a9aef pinned the harness with all 104 scenarios. At 982657f51 the active baseline retained all 95 scenario hashes and harness revisions. Of those entries, 78 still matched this snapshot and 17 contained fewer differences. Restoring the snapshot would reintroduce 92 rule signatures and three data signatures.
