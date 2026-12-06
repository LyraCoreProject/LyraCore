# Recipe: add an opcode

The Native Host passes each in-world client packet to the `native_world_receive` reducer in
`module/src/native/mod.rs`, which calls `receive` in `module/src/native/world.rs`.

## 1. Establish the build-5875 layout

Find the message in `wow_world_messages::vanilla` and compare it with the client or an authoritative
protocol implementation. Some generated layouts differ from 1.12.1. Put bounded custom readers and
packet builders in `crates/lyracore-protocol/src/codec/`.

Test the bytes, lengths and opcodes. Gate counts, booleans, sized strings and compressed data before
calling a generated reader that can panic or allocate from an unchecked field. A reader reachable
at Character selection or in the Login Queue needs the same protection as an in-world reader.

## 2. Put the gameplay rule in its owning Module code

Resolve the Actor from the authenticated World Session. Keep presence, ownership, map, Instance and
recipient Gates in the owning Module file, with indexes and partition-scoped spatial helpers. A
request must not supply its own authority.

An expected Refusal must leave durable state unchanged unless the behavior explicitly defines a
partial result. Return it as a type, as [the coding standards](../../CODING_STANDARDS.md) say. A
transport or decoding failure is a `String` error, which ends the World Session; it remains
distinct from a gameplay Refusal.

## 3. Add state only when the behavior needs it

Add or extend a table in the owning Module file. Follow the additive migration rules in
[danger zones](../danger-zones.md). Native request handling reads the Shard directly.

If login or map entry must restore the state, update the entry path too. Persistent state and
transient notifications have different replay requirements.

## 4. Dispatch and deliver

Dispatch lives in `receive` in `module/src/native/world.rs`. It offers each message to the Protocol
Families under `module/src/native/` in a fixed order; each family's `receive` matches the message
first and hands back `Unhandled::Declined` for one it does not own. Add the opcode in one place: a
`ClientOpcodeMessage::CMSG_...` arm in your family's `receive` (in `GuildRequest::of` or
`PartyRequest::of` for those families). Run the family's Gates and Realm forwarding inside the arm,
never before the match. A new family joins the `or_else` chain in `world.rs`; a message no family
owns reaches the dispatcher's own `match message` and, without an arm there, falls to
`_ => return Ok(())`: the Module drops the request silently.

A raw `opcode` check before `lyracore_protocol::world::decode` is only for a custom reader from
step 1. Then run the opcode inventory in [Benilla compatibility](../benilla-compatibility.md).

Preserve the opcode's behavior in every state where the client sends it,
including packets still in flight after logout and acknowledgements during teleport.

Build replies with the protocol crate and emit them through the native send functions. State
changes use the owning native Relay. Select recipients in the Module using World Sessions and AOI
Grants. Keep owner-private fields out of Peer CREATE and AOI VALUES packets.

A map change clears the old audience. Connection notifications can still arrive while loading;
AOI entry must put self CREATE before the destination's dependent updates. Test the ordering when
the new opcode participates in that path.

## 5. Verify each affected boundary

Cover each boundary the change touches with the tier that sees it, as [testing](../testing.md)
lays out. What only a real client shows (acknowledgements, UI, follow-up behavior) gets a section in
[`checks.md`](../../.claude/skills/verify-lyracore/checks.md). A change to native reducer arguments
or the Host's BSATN delivery types must update both Host and Module and pass the native protocol
check.
