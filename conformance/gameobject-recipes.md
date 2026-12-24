# Solo GameObject recording recipes

Build 5875, vMaNGOS `d9173eca`, schema 3. These are source traces and existing scenario examples. No new recordings here.

Start alive, on foot, controlling yourself, with free bag space. Use the actual spawn for spawn-specific scripts. For an isolated template, bind a `gameobject` fixture with `id = "obj"`, its entry and `offset = 2.0`. Wait for CREATE. Check phase, quest prerequisites, visibility, spawn, interaction flags, distance and cooldown. Keep clear line of sight. **Use** below means

```toml
send = { opcode = "CMSG_GAMEOBJ_USE", target = { fixture = "obj" } }
```

On wire this is 0x00B1 and the full 8-byte little-endian object GUID. Wait through the map update and any cast or script delay. A pose change alone proves no quest credit. Check the objective counter, item count or quest status after the relevant step.

| Object type | Steps and expected result |
|---|---|
| Door 0 | Carry every nonzero item key for direct use. Use once, check pose and spawn script, wait for reset. Try Iron Gate 175611. For a pickable lock use Open below. |
| Button or lever 1 | Use from the clear side, especially display 295. Check pose, spawn script, linked trap and the remote door separately. Lever 17156 resets after 3 s. |
| Questgiver 2 | Use the poster (47 offers quest 180 to eligible Alliance characters). Read the prepared menu or details, select the offered quest if needed, then accept with the poster GUID. For turn-in, complete, request reward if prompted, then choose reward with the same GUID. |
| Chest, herb or vein 3 | Stand within reach at level ≥ chest level minus ten. **Open**, wait for loot response, then **Take**. Direct use runs scripts and the linked trap only. A quest item counts on collection. |
| Generic 5 | Direct use is ignored. Follow the specific quest spell, event or script that names it. No universal click. |
| Trap 6 | Wait for start delay, then move an eligible target inside its trigger radius or use the linked parent. Check cast, effect and charge consumption. For disarm, Open with disarm lock type. |
| Chair 7 | Stand beside the nearest seat, Use, acknowledge near teleport, check position, facing and sit height. Chair 2413 has one medium slot. |
| Spell focus 8 | Stand inside its focus radius and cast the recipe or quest spell requiring that focus. Check the spell result. Direct use can trigger a linked object but does not cast the recipe. |
| Text 9 and page-bearing goober | Query the template for the first page ID. Send `CMSG_PAGE_TEXT_QUERY` with `page` set to that ID. Read the returned chain until next ID zero. A goober first sends the page notification with the object GUID. |
| Goober 10 | Accept its quest and keep it incomplete. Use or Open according to lock. Check page or gossip, event or spawn script, objective, linked trap, animation and spell. A script may change quest status before credit. Demon Seed 3524 shows activation. |
| Camera 13 | Use, observe cinematic start and configured event. Advance cameras and complete the cinematic. |
| Mailbox 19 | Send `CMSG_GET_MAIL_LIST` with the mailbox fixture target, then a mail action with its GUID and returned mail ID. |
| Bobber 17 and fishing hole 25 | Equip pole, cast Fishing toward valid water, wait for your bobber's splash (sound 3355 and custom animation), Use your bobber before expiry. On success **Take** from the returned loot GUID, possibly a nearby pool. Early use gives not-hooked, failed roll gives escaped. For a direct pool test Use Muddy Churning Waters 180369 as in `loot_muddy_churning_waters` and check item 19975. |
| Spellcaster 22 | Pick a non-party-only object with charges. Use, check spell and charge change. |
| Meeting stone 23 | Send `CMSG_MEETINGSTONE_JOIN` with the stone target and check queue status. Ordinary Use returns immediately. |

**Open** uses a known active spell with effect 33 or 59 matching the Lock.dbc skill type and requirement, or the matching key as the casting item. A keyless chest still needs a nonzero lock ID with a matching Opening type. Spell.cpp:5998 rejects lock ID zero as ALREADY_OPEN. Send 0x012E with spell ID u32, target mask **0x0800** u16 and packed object GUID, or 0x00AB with bag, slot and spell index bytes then that target. Wait for cast completion. At wire-harness `645b27e`, `src/scenario.rs:2879` emits unit mask 2 for a normal target and item mask 16 for an item. A fixture name alone cannot encode this object cast. Record a driver limitation if it cannot be sent. The Shallow Grave example uses spell 10731 with implicit targeting, a different path.

**Take** uses the slots sent in SMSG_LOOT_RESPONSE. Send 0x0108 with each desired slot byte, 0x015E for available money, then 0x015F with the returned full loot GUID. Never send 0x015D to open a GameObject. The reference rejects non-unit targets there.

Sources in `src/game` at the pin include `Handlers/SpellHandler.cpp:230`, `Objects/GameObject.cpp:348,1398,2189`, `Spells/SpellEffects.cpp:2048,2100`, `Spells/Spell.cpp:7869`, `Objects/Player.cpp:7643`, `Handlers/LootHandler.cpp::HandleLootOpcode`, `Handlers/MailHandler.cpp:720` and `Handlers/QueryHandler.cpp:263`. Group rituals, battleground flags, transport movement and decorative objects have no generic solo click recipe.
