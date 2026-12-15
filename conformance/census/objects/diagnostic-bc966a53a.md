# GameObject diagnostic on bc966a53a

**8 of 82 matched, 74 differed, and no property failed.** All 82 used the original scenario and reference on Core `bc966a53a535e0057108069ecff39aed8a6cd3d0`. The runner completed the cinematic and checked every participant before use. The [per-draw report](diagnostic-bc966a53a.tsv) includes hashes for this run and the chair controls. The [frozen score](final.md) remains 6 passes, 76 mismatches, 3 ineligible and 15 blocked.

The eight matches were 179552, 142071, 163313, 178825, 180433, 157820, 176562 and 18895. Schematic 179552 and 157820 account for the two additional matches.

## All 57 chairs

Every opening put the player on map 449 at (16000, 14300, 500). The table shows the last world-state initialization (706) and weather (756) before use. None of the returning logins started a cinematic.

| Login | Zone in 706 | Explored before use | On sitting |
| --- | ---: | --- | --- |
| vMaNGOS | 2918 | 125 | No zone change. Area 2918, bit 0 |
| Core, cinematic completed before seat terrain was installed | 12 | Empty | 706 for 2918 and 756. Area 2918, bit 989 |
| Core, returning with seat terrain loaded | 2918 | 125 | No zone change. Area 2918, bit 989 |

The returning control logged out, marked one second played to select the returning profile, restored Northshire Valley (area 9, bit 125), then reconnected. We checked the session and entity zone, explored rows and opening packets. On both returning sides, field 1114 was 536870912. The last zone update was the opening 706 followed by 756 with grade, instant, sound and weather type all zero. The extra pair during use came from setup. Core sends the pair when the zone changes in `module/src/native/environment.rs:34–49,64–71`. Stand state 669 preceded teleport 199 on both sides.

The remaining difference is the raw terrain flag. Both sides reported area 2918 in 504. The reference wrote field 1111 = 1. Core wrote field 1141 = 536870912. Changing only the test copy of area 2918 from bit 989 to 0 made both controls (29744 and 111222) match. AreaTable and the World row agree on 989, so that substitution would corrupt normal area data.

At vMaNGOS `d9173eca`, `GridMap.cpp:930–940,1290–1305` distinguishes the terrain flag from the area resolved with the map. `Player.cpp:6152–6174` uses the flag for exploration and resolves the area separately. Core looks up a nonzero cell area in `module/src/terrain.rs:192–195,325–336` and stores its template bit in `module/src/exploration.rs:31–59`. The importer takes that bit from the area row in `importer/src/dbc_source.rs:104`. Core cannot represent flag 0 alongside resolved area 2918 here. This evidence covers the artificial map-449 positions. It does not establish how often a player encounters that fallback on normal terrain.

## Other 17 draws

Counts overlap where a second packet differs in the same draw. Paths below are relative to `module/src`.

- Eight openings (13891, 104569, 161527, 334, 164781, 85563, 3726, 1733) sent broad GameObject values and rotation before loot. The reference sent a sparse 169 with state, dynamic flags and animation progress after 352 and 588. See `native/object.rs:234–261`. Relog differences in player state need separate fixture checks.
- Three activations (175788, 17188, 6907) lacked NO_DESPAWN in field 9. Reference and Core gave 33 and 1 for the button, 37 and 5 for the other two. Compare vMaNGOS `GameObject.cpp:990–995` with `native/object.rs:123–141,181–194`.
- Two quest refreshes (21042 and 259) now arrive. The reference sends object refresh, item CREATE, 358, 382, quest values. Core sends item CREATE, 358, quest values, object refresh, 382. See `native/quest.rs:1128–1129` and `native/object.rs:62–89`.
- Practice Lockbox 178245 sent destroy 170 in place of the empty type-2 loot window 352. See `gameobject.rs:3965–3973` and `native/loot.rs:435–445`.
- Three goobers (17188, 6907, 181598) also sent full values and rotation in place of a sparse update. Together with the eight loot cases this affects 11 draws.
- Two gathering spells (2366 on 3726 and 10248 on 1733) received only the object in the 306 hit list. The reference listed player then object. `native/spell.rs:1220–1222` returns a single-target packet for a GameObject before considering the unit results.
- Both fissures (176912, 176919) still differ in 306. Roar 18431 hit the fissure on the reference and the player on Core. Eruption 17731 hit player and fissure on the reference and only the player on Core. See `spell/cast/resolve.rs:1672–1674,1991–2008` and `native/object.rs:304–311,332–350`. Both sides sent damage 592.

### Fissure controls

The original seed omitted `first_unit_target`. We restored 22 on Roar and 18 on Eruption from the first implicit target as in `importer/src/spell.rs:1271`. Both controls then matched source mask 32 and destination plus unit mask 66, including the coordinates. Adding level 60 human warrior stats (base health 1689, stamina 110) restored max health from 945 to 2609. The early death and missing coordinates were fixture errors. The hit lists above still differed with those rows present.

### Silithyst Geyser 181598

The first fixture omitted child spell 29519. A separate control seeded 29519, its child 30176 and the World restriction `spell_area(29519,1377)`. Outside Silithus, the reference rejected 29519 with 304, reason 93, argument 1377. Core sent 306 and applied aura 29519. Follow the triggered cast from `spell/cast/scripted_effect.rs:1065–1066,573–578` to `spell/cast/resolve.rs:3166–3192` and compare the location check at lines 4230–4233 and `spell/cast/rules.rs:161–184`. After animation 533 the reference destroyed the object and Core reset it. That second difference depends on placement delay at `gameobject.rs:1938–1954`, so it needs a matching respawn fixture before attribution.

## Follow-up on despawn and reconnect

Nine controls found no additional Core failure specific to despawn or reconnect. They leave the diagnostic counts above unchanged.

- The reference fixture uses `.gobject add` without a delay. vMaNGOS `GameObject.cpp:81,924–925` defaults to 25 seconds. Core's standalone fixture sets both bounds to zero in `module/src/debug/mod.rs:354–357`. Giving 181598 the same 25-second bounds produced 533 then 170 on both sides. The separate 29519 cast difference remains.
- We compared the opening and returning CREATE packets for 13891, 104569, 161527, 334, 164781, 85563, 3726 and 1733. We restored Northshire bit 125, level 60 warrior stats and World bonding 4 for items 5339, 7345, 11114, 2659 and 6782. All five bound flags then matched at pickup and reconnect.
- All eight inventory slot maps matched by item entry. Each side retained exactly the item and count from its own loot window. For 164781 the reference rolled two of 11188 and Core rolled three, both within the seeded range of one to three. The remaining differences in the player, starter items and object values were present before opening the loot window. They give no evidence of a new persistence failure.

## Corrected map 449 control

The synthetic chair cell in the first diagnostic supplied the wrong terrain. A cell with area 2918 correctly selects bit 989. The reference has no such cell at the seat. The original diagnostic and [first score](final.md) remain on file.

At the scored commit `982657f51`, the World import in `importer/src/dbc_source.rs:246` and `importer/src/map_catalogue.rs:31–76` combines the Map.dbc directory name with the selected map_template row. Map 449 is AlliancePVPBarracks with linked zone 2918. The bounded terrain reader at `importer/src/terrain.rs:11–22,265–271` has no map 449 mapping. A direct request for that slice would error. Independently, the client archive check found the WDT only in terrain.MPQ. Its MAIN table has zero present tiles out of 4096 by the test at `terrain.rs:72–78`. WDT SHA-256 is `e10387db4aedad0be14e4bb63b453bf28ddb8b067bfd582b487e5bd244d9c33a`.

All 57 diagnostic packs now leave the cell absent and keep area 2918 at bit 989. After cinematic completion they load map 449 before reconnecting with Northshire bit 125. We replayed only 29744 on `bc966a53a`. The reference opened in 2918, Core in 12. Both sent 669 before 199. Core missed two packets at sit, 504 for area 2918 and 169 with field 1111 = 1. There were zero property failures. The corrected control still differs because that build returns no area for a missing cell in `module/src/terrain.rs:192–195,325–336`. Report SHA-256 is `bcf7c2dd2cc521445af673ab77879a83edb8d70708b3a9247d11c8e469e082f7`.
