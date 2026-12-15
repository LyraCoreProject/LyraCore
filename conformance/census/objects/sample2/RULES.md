# GameObject sample 2 opening

**Recording is on hold.** The [active mover opening](https://github.com/LyraCoreProject/LyraCore/blob/b17ec3f0a5bd443e66e5ce5cf45caf05e5fbfbc1/conformance/census/samples/results/packs/opening.md) at `b17ec3f0a` lacks forced movement acknowledgements. Wait for the replacement revision, then pin its opening here before drawing. Do not record sample 2 with the previous opening.

From that revision's `conformance/census/samples/results/packs/` directory, run each installer once per fresh disposable checkout.

1. Apply the recorder adapter changes, then run `python3 install.py wire PATH_TO_RECORDER` before building the recorder.
2. Stage the Core test transport, then run `python3 install.py core PATH_TO_CORE` before compiling tests.

On each self CREATE of kind 2 or 3, send `CMSG_SET_ACTIVE_MOVER` (618) with the full nonzero player GUID as eight little-endian bytes before cinematic completion, grants or actions. Repeat on reconnect and on the new self CREATE after a world port. A near teleport alone, a values update or another unit's CREATE does not trigger 618. Keep opening packets, movement acknowledgements and action replies separate.

Wait for the next combined build before drawing or replaying. The [sampling plan](../sample2-plan.md) remains provisional. Keep the original opening for sample 1.

## Seed checks

Follow the [shared dependency and readback protocol](https://github.com/LyraCoreProject/LyraCore/blob/8ef0ada06f9a75c75dbc4b532f94111e0a4403db/conformance/census/samples/results/packs/README.md). Use the importer output for the exact Core revision. Include both reference recordings and all action dependencies. Follow nested loot, property weights, random properties, enchantments and triggered or scripted spells until no new rows appear. Keep importer gaps separate. Before login, read back the expected primary keys from Core. A missing seeded key is a setup failure.
