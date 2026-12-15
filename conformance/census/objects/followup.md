# Follow-up on 16 open GameObjects

One new comparison on Core `982657f51` reproduced the badge failure. Fifteen draws still lack a valid comparison. The [first results](results.tsv) and [score](score.md) remain unchanged. No draw was replaced.

## Two quest givers miss the same update

On barrel 259 the fixture granted completed quest 285. The player claimed its reward at the barrel, received offer 286 and accepted it. The fixture included both quest roles, the prerequisite, the max-level reward and bound item 2625. The first replay reported six differences. Grouping values by object leaves one missing update.

| Checkpoint | vMaNGOS d9173eca3 | Core 982657f51 |
| --- | --- | --- |
| Turn in 285 | Player fields 198 and 199 cleared together with 600 copper in 1176 | Same values in two packets |
| Accept 286 | First update 169 on the barrel, field 19 = 0 and field 24 = 100 | No barrel update |
| Accept 286 | Item 2625 created, inventory fields 536/537 point to it, quest fields 198/199 = 286/16777216 | Same item, owner, link and quest after GUID mapping and grouping |

The diagnostic captured Core's 169 packets separately from the first report. The missing update matches [badge 21042](review.md). [Visibility](https://github.com/LyraCoreProject/LyraCore/blob/982657f51b653dde65bbcadd2e6c515fc645ffd7/module/src/native/visibility.rs#L167-L170) tracks activation only for chests. [Refresh](https://github.com/LyraCoreProject/LyraCore/blob/982657f51b653dde65bbcadd2e6c515fc645ffd7/module/src/native/object.rs#L59-L82) skips grants without that state. Both objects are type 2.

## Four previously recorded draws

| Entry | Why the original recording cannot decide the result |
| --- | --- |
| 101812 | The map 33 lever at spawn 32443 runs command 11 on Courtyard Door 18895, spawn 20835. The instance attempt found zero of two expected field 14 updates at the checked path. Movement traffic also entered the second use. The isolated trace proves only the lever moved. |
| 141857 | The original stone lacked Servant of Grol 7669. Using the observed spawn with 8386 did not establish the [10834 effect](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/scripts/eastern_kingdoms/blasted_lands/blasted_lands.cpp#L29-L50). |
| 177366 | The first use with item 14547 reached the portal. The repeat lacked 18762. Script 32568 summons Guardian 11937, removes the portal after two seconds and reloads it after 900 seconds. The isolated copy skips that sequence. |
| 179558 | Spawn 40135 starts in state 2 with delay −21600. Script 7496, command 9, brings it up for 7200 seconds after 12 seconds. The visible copy's field 9 difference of 37 versus 5 cannot establish a failure during that event. |

## Six blocked setups

| Entry | Remaining requirement |
| --- | --- |
| 113529 | Cannon 16636 triggered buddy spell 4170. The two reference runs gave field 9 values 37 and 5 across reset. Keep bit 32 observable. |
| 180751 | With pole 6256, an owned bobber and a placed pool, the two takes differed by 146 rules including movement and equipment. No verified pair proves the catch came from Floating Wreckage. |
| 180891 | The invitation reached the transfer. Ambient movement and object updates still differed between reference runs. |
| 181551 | Heigan's [sector assignment and Plague Wave](bindings.md) require the encounter. Casting 29371 alone bypasses the trap. |
| 176500 | The earlier party pilot reached the transfer. Verifying the corrected declarations for 197, 706 and 756 requires a second connected client. |
| 179830 | The stand requires an active Warsong Gulch match and a Horde pickup. The single-client limit prevents that setup. |

## Other five previously unrecorded draws

| Entry | Follow-up |
| --- | --- |
| 179673 | Adding Soul Shard 6265 to item 18629 verified 23061, reagent removal and activation with fields 9 = 33 and 14 = 0. The [ritual script](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/scripts/kalimdor/feralas/dire_maul/dreadsteed_ritual.cpp#L745-L793) needs the Dire Maul ritual player and aura object for 23226. The seed check stopped replay. Second use and the ritual remain unverified. |
| 180544 | The two summons gave 15212 and 15209. Both are [legal Templars](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/scripts/kalimdor/silithus/silithus.cpp#L66-L78). The effects and speech depend on the roll. |
| 180529 | The menu and summon ran. The repeat had 38 differences including item identities and additional summon updates. No verified pair. |
| 180539 | After declaring inventory error 274 and isolating the spawn, the first take reached the summon. The repeat failed all five equipment assertions, the menu and the summon. |
| 105581 | Checking the receiving slot instead of assuming item 791 exposed two different rewards, 6149 and 9840. The 691 loot rows and random properties require checks for each branch through reconnect. Neither roll establishes a Core failure. |

## Driver and evidence

The [private patch](driver.patch) binds observed stone and portal GUIDs for spell and item use. It permits quest turn-in and gossip requests on GameObjects. For a declared gossip menu it checks the source GUID in 381 because concurrent 169 updates can target the player. All those updates remain in the comparison. The Argus build passed 24 spell tests and two ritual tests.

[Artifact digests](followup.tsv) identify the two new verified pairs and the barrel's first report. The [raw Core values](barrel-values.txt) come from the diagnostic replay. The earlier attempts remain in the original ledger.
