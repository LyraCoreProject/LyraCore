# The Module refuses movement that cannot happen

`module/src/world/plausibility.rs` writes a `game_movement_violation` row for a speed or a jump that no
Character can reach, and the movement stands. `docs/release-notes-0.1.md` names this as a reason that a Realm
is not safe in public. Refuse the movement instead.

The Native Host relays motion to observers before the Module commits it (ADR 0006), so a refusal arrives when
others have already seen the step. Decide, and write down in the pull request:
- Which position the Character returns to, and how the client is moved there without a loop of corrections.
- How a refusal is ordered against knockback, a teleport, a transport, a speed change that is still on its
  way to the client, and the next packets of the same client.
- What an honest client on a bad line looks like, and why it is never refused.
- What observers are sent, and what a creature that chases the Character sees.

Files: `module/src/world/plausibility.rs`, `module/src/motion.rs`, `native-host/src/motion.rs`.
