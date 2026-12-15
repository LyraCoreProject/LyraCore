# First replay of 100 ordinary quests

The patch 10 frame contains 3,286 ordinary solo candidates. We excluded the 208 distinct quests completed at research commit `9421cca57`. The sample covers the remaining 3,078 candidates. It does not estimate overall gameplay.

Before recording, we generated a 256-bit seed from system randomness and ranked each eligible ID by SHA-256 of the seed bytes followed by the four-byte big-endian ID. Run `python3 draw.py` to reproduce `quests.txt`. Keep the first 100 without replacements.

Score each selected quest once on one Core revision. Count a pass only after a verified recording, successful setup and a passing first replay. Report the pass fraction over all 100 with a 95% Wilson interval, and separately over completed comparisons. The latter subset can be biased. Count confirmed Core mismatches, fixture or setup failures and quests without a recording separately. Flag any supplied objectives. Freeze the first results before routing fixes.
