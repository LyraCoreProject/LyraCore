# Blind spell and creature sample

The [protocol](RULES.md) and [selection program](draw.py) must be committed before selection. Keep the private destination outside the public branch. Use `python3 draw.py create PRIVATE_DIRECTORY` once. Creation requires a nonexistent directory. Use `python3 draw.py verify PRIVATE_DIRECTORY` to recompute both orders without printing any IDs. Never publish seeds, selected rows or case files during the blind phase.

For single-character reference captures, prepare a disposable census recorder with the shared [movement installation](../samples/results/packs/opening.md). Then apply [receive-clock.patch](../samples/results/packs/receive-clock.patch), [swing-replies.patch](../samples/results/packs/swing-replies.patch) and [private-receive.patch](private-receive.patch) in order. Only the final test character connection enables raw frame retention at the start of player login. Authentication and the operator's setup session are excluded. The private recorder output directory receives a sidecar per capture keyed by scenario and the recording timestamp. Each entry is a login-relative millisecond timestamp, opcode and body byte array. Preserve the send clock log separately. Treat all sidecars and logs as private. Confirm that all packet opcodes are present in order and that times are monotonic before accepting the evidence. A missing body or incomplete opening invalidates the setup.

Use the same packet coverage at the candidate transport boundary before decoding. Keep test database readback, wire comparison, source decision, coverage notes and evidence hashes together. A strict reference repeat difference must remain visible even when the source allows both branches.

[COMBINED30 partial results and early stop](partial-c30.md)
