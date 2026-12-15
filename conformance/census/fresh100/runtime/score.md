# Fresh quests at bc966a53a

The [verdicts](results.tsv) and [evidence](evidence.tsv) cover 50 of the 100 draws. 31 pass, 16 mismatch, 0 are ineligible, 3 remain blocked and 50 are pending. [Login checks](approval.tsv) found 41 differing skill lists and 18 differing inactive rage caps. These counts overlap.

The observed pass fraction is 31/100 with a 95% Wilson interval of 22.8% to 40.6%. Identification bounds are 31% to 84%. The completed comparisons give 31/47 (66.0%), potentially biased by unresolved draws. 3 passes have unchecked rates (1178, 1092, 145). The verdict notes identify each context.

Source locations are under `src/game` at vMaNGOS `d9173eca3ea08dd985c52dabbcc826898d1d0b77`. Each verdict records one decisive difference or the checks supporting the pass. Packet evidence uses SHA-256 of the first admitted opening, outgoing request log, decoded responses and storage snapshot, both Tier 1 comparisons and the run log, in that order. The opening file ends before gameplay and its input count covers that interval only. The request log covers the rest. A dash indicates no artifact or no applicable mismatch field.
