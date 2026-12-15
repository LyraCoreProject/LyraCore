# Binding the ten event and summoned objects

The [first setup review](setup.md) describes the original driver. Each case below keeps its original action. The private driver changes no harness release, Core pin or gameplay code. The spell sample's object target mask works for spell casts on a placed fixture. A later use needs the GUID the recorder learned during play.

| Entry | What the recorder must observe |
| --- | --- |
| 176500 | Spell 11420 consumes rune 17032. A second client in the Mage's party must see the portal CREATE, with the Mage as creator, and use that GUID. Check spell 17610 and the Thunder Bluff destination. |
| 180751 | Bind bobber 35591 to its fisher after casting 18248 near Floating Wreckage. Stop waiting on custom animation 179 for that exact GUID, then use the bobber. Require the pool's loot rather than arbitrary open-water loot. |
| 179830 | The Horde participant must see the Silverwing stand, spawn 90000, during an active Warsong Gulch match. Entry alone cannot establish a pickup. The match must start, the participant must reach it and the carry state must change. |
| 113529 | Address the visible cannon 113531 at spawn 16636. Its script targets buddy 113529 within ten yards and casts 4170. The original driver permitted persistent spawn targets only for status queries. |
| 180891 | The hidden trap has no client CREATE. Start Lunar Festival event 7 at spawn 65537 beside focus 180867, then use invitation 21711. Spell 26373 targets 180891 in `spell_script_target`. Check spell 26448 and the transfer to map 1 at 7590, −2226, 471. |
| 176912, 176919 | [Onyxia's third phase](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/scripts/kalimdor/dustwallow_marsh/onyxias_lair/boss_onyxia.cpp#L540) uses Bellowing Roar 18431. Its second effect targets these entries. Each fissure must activate and produce Eruption 17731. Supplying the trigger spell can test activation, but casting it alone cannot pass. |
| 178018, 178040 | The two lava props share displays with fissures. Neither has a radius, a spell or a target row for 18431 or 17731. The driver cannot infer a trigger from a display ID. |
| 181551 | [Heigan's instance script](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/scripts/eastern_kingdoms/eastern_plaguelands/naxxramas/instance_naxxramas.cpp#L482) assigns the spawned trap to a sector. [The encounter](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/scripts/eastern_kingdoms/eastern_plaguelands/naxxramas/boss_heigan.cpp#L245) uses that GUID with a summoned Plague Wave and sends the animation. A direct cast of 29371 would skip the object. |

## Private driver changes

The runner resolves objects from the acting client's CREATE packets, removes objects on departure and rejects missing or ambiguous bindings. It checks the creator's two GUID words for summons and the spawn number for fixed objects. The ordinary opening-fixture check cannot apply to a later CREATE. The runner checks the binding at send time instead. The existing decoder already reads 179 and sound 632. The fishing checkpoint ends at the bound bobber's splash. The private fixture grants the skill rank needed for the pole and for gathering, lockpicking or Engineering. The quest acceptance request can now name a GameObject fixture.

The replay fixture checks template links before admission. Missing spawn scripts, loot references, linked traps, page text or spell dependencies halt that case. A verified pair can therefore remain outside the completed comparisons.

## Follow-up checks

The [private patch](driver.patch) applies to wire-harness dc846e148. The object target and quest item bindings include earlier private quest work. The page-text decoder reads a full GUID. The execute-log decoder accepts the additional target records used by summons. The crystal rule distinguishes the stack on item 11188 from field 14 on unrelated objects. Both the receipt and the stack after reconnect must agree with the loot roll.

For 176912 and 176919, the driver checks Eruption 17731 on the actor. Its 1312 base plus a 1–375 roll must account for the health loss from 2609. The comparator adjusts subsequent health by the same roll difference so regeneration remains comparable. The original traces retain damage of 1424 and 1447. Each fixture includes both spells, 104 script target rows and all 52 referenced trap templates. Only the drawn trap is placed.

The Human Rogue initially lacked a home. The corrected fixture uses the race and class start position. Item 5950 lacked bonding 4 in the first fixture for 21042. After correction the item matched and the missing badge refresh remained. See [the report review](review.md).
