# Returning login before quest replay

All 100 fixtures needed returning-character history. The [opening audit](login-audit.tsv) checks the frozen scenario and both trace digests for each draw. All 200 openings contain login verification (566). None contains the intro trigger (250). No scenario sends a cinematic request in its recorded steps.

The recording adapter supplies the sequence that precedes those traces. In `adapters/vmangos/fixture.rs`, the normal player connects and sends `CMSG_COMPLETE_CINEMATIC` (252) during fixture preparation, before leveling and placement. The adapter drops that client and calls `reconnect_checked`. In `adapters/mod.rs` the reconnect starts another player login and captures its opening. The completion request belongs to the earlier session. Its presence is established by the adapter path, not a recorded client packet.

## Fixture and stop conditions

The original Core fixture created a fresh character and entered the world directly. At the inspected parity revision `932e22f2e18dc304b1d15ee7625fa415020804cf`, `module/src/character.rs` tests zero played seconds to decide whether to start the intro. The separate first-login flag controls skill initialization. The fixture uses one played second as a positive sentinel because the precise duration of the setup session is unavailable. It sets first login false and restores the first reference's combat skill values before connecting. This prevents the existing-character backfill from granting the level cap. One pair differs in defense skill during ambient combat. Keep both values in the evidence and use the first capture as the opening anchor.

The private Tier 1 adapter checks the session after entry and again immediately before forwarding the first scenario request. It rejects an intro trigger anywhere in the opening, an active cinematic or camera, a remote or redirected viewpoint, a ghost, any nonzero undetectable deadline, GM invisibility, god mode, pending teleport or premature control of the mover. It checks the online and returning-login fields and verifies combat skill values and caps at entry. The mover stays unconfirmed until the recorded client takes control. A failed check stops the scenario as a setup error and preserves the state readback.

These are reference checks and fixture requirements. Actual Core state must be verified at the selected scoring revision before replay. The archived rehearsal digests predate the login profiles. The next export binds each profile to its scenario and reference hashes.
