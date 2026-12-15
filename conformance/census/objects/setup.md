# Cases needing a live object binding or event

Ten of the 100 cases lack a way to establish the required action with the recording driver. These are setup failures. No Core verdict follows from them. The [case definitions](contexts.jsonl) contain the template data and spawn identities.

The [fixture types](https://github.com/LyraCoreProject/wire-harness/blob/dc846e1489e94487084000d8e893c35abc3118c4/src/scenario.rs#L63) can place a template at an offset. They cannot attach the placed object to a summoner or an encounter. The driver's [target list](https://github.com/LyraCoreProject/wire-harness/blob/dc846e1489e94487084000d8e893c35abc3118c4/src/scenario.rs#L961) has no binding for a new portal or bobber. [Spawn targets](https://github.com/LyraCoreProject/wire-harness/blob/dc846e1489e94487084000d8e893c35abc3118c4/src/scenario.rs#L1978) only support quest status. The local spell-target changes allow casting at a fixture but leave those constraints intact.

| Recipe | Entry | Missing setup |
| --- | --- | --- |
| Fishing | 180751 | Floating Wreckage requires using the player's bobber on splash near the pool. Clicking the pool directly would skip the catch. |
| Spellcaster | 176500 | The party portal from spell 11420 needs its actual owner and a second party member to use it and transfer via 17610. A placed portal lacks the summoner. |
| Flag | 179830 | Spawn 90000 on map 489 belongs to battleground event 0/0. A template placed outside the match cannot transfer flag ownership. |
| Trap | 113529 | Cannon spawn 16636 runs GameObject script command 15 for spell 4170 with buddy 113529 within 10 yards. The template fixture cannot bind the scripted cannon to its persistent spawn. |
| Trap | 178018, 178040 | These Onyxia encounter objects have one charge each, no trigger radius and no spell. No encounter controller drives them in isolation. |
| Trap | 176912, 176919, 181551 | The Eruption objects have zero trigger radius. The first pair needs the Onyxia encounter on map 249 for spell 17731. The last needs the Naxxramas encounter on map 533 for spell 29371. |
| Trap | 180891 | Spell 26448 belongs to a server-only holiday teleport trap with zero radius. The fixture requires a visible object and cannot bind this trigger. |
