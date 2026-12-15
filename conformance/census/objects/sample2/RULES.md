# GameObject sample 2 opening

Use [packs/opening.md](https://github.com/LyraCoreProject/LyraCore/blob/b17ec3f0a5bd443e66e5ce5cf45caf05e5fbfbc1/conformance/census/samples/results/packs/opening.md) at `b17ec3f0a5bd443e66e5ce5cf45caf05e5fbfbc1` for every reference and Core replay. This opening is fixed before the draw.

From that revision's `conformance/census/samples/results/packs/` directory, run each installer once per fresh disposable checkout.

1. Apply the recorder adapter changes, then run `python3 install.py wire PATH_TO_RECORDER` before building the recorder.
2. Stage the Core test transport, then run `python3 install.py core PATH_TO_CORE` before compiling tests.

On each self CREATE of kind 2 or 3, send `CMSG_SET_ACTIVE_MOVER` (618) with the full nonzero player GUID as eight little-endian bytes before cinematic completion, grants or actions. Repeat on reconnect and on the new self CREATE after a world port. A near teleport alone, a values update or another unit's CREATE does not trigger 618. Keep opening packets, movement acknowledgements and action replies separate.

Wait for the next combined build before drawing or replaying. The [sampling plan](../sample2-plan.md) remains provisional. Keep the original opening for sample 1.
