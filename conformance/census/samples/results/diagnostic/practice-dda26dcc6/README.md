# COMBINED18 practice

All 100 disclosed creatures ran on dda26dcc6ff354a39361929d909a061c19095f2c with the COMBINED17 World. The release Wasm SHA-256 was `2371bafb825e9d22fadc2d3611bcba67b8a70fc4791622c96af4ffcf4ca19910`. We retained the first creature from the transport build check. The 40 spell runs on this build are partial diagnostics. A separate build is used for the full spell comparison.

Seven creature runs had no reported strict difference (13, 27, 54, 61, 68, 72 and 75). This is a single candidate run per draw. It supplies no hidden score. The [packet and rule table](creatures.tsv) includes overlapping differences, comparator alignment failures, state changes, assertion failures and incomplete timing evidence. Draws appear under every applicable rule. A count difference alone cannot establish an illegal random outcome.

* **27 skinnable corpses regained the combat flag.** Both references ended with the bit clear. In draw 1, field 46 went from 524288 to 67108864. Core sent that transition and then 67633152 at the same instant. The extra bit is 524288. Unit.cpp 7320, 4650 and 6105 clear it on death. This exceeds the 20% hold threshold. The 28th terminal contrast is draw 92, where the combat branches differ.
* In 70 histories field 143 went from 12 to 13 on both references and from 12 to 12 to 13 on Core. The second live update creates a redundant notification. The owner traced both issues to the delayed corpse update and supplied 898943ee3. The table separately identifies differing final flags.
* On 87 and 98, Core refused the finisher with reason 19 (caster dead). The missing kill, loot and credit are consequences. Establish the legality of the preceding fight before classifying the deaths. On 92 both references experienced fear. On 30 the stun affected a different request. These differences alone establish no refusal bug.
* A trigger on 4 was initially outside the listed abilities. Template aura 10022 can trigger 3583 (spell_template, build 5302). The checker now follows triggers from default template passives even when hidden from CREATE (Creature.cpp 2886–2904). Ability membership does not prove a valid proc, target or rate.
* Four GO spells seen on both references did not appear in the corresponding candidate histories. No absence is classified as a defect without a mandatory deadline and the required gate evidence. Untimed openings and hidden gates remain explicitly unchecked.

[Clock calibration](clock.md) uses the same disclosed captures. These findings do not revise the original sample scores.
