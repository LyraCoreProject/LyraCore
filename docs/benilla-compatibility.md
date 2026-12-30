# Benilla protocol compatibility

`lyracore-protocol` pins the independent Benilla codec in `crates/lyracore-protocol/Cargo.toml`. Its
tests compare movement and other packet layouts with that codec. The native TCP check
([`check.py`](../native-host/check.py)) runs separately against the real Module, using a Python
client that implements logon, header encryption and the checked packet layouts. These tests do not
establish every gameplay path or real-client presentation.

## Generate the opcode inventory

```sh
mkdir -p "$HOME/.cache/lyracore-scratch/conformance"
cargo run --locked --quiet -p lyracore-protocol --example benilla_inventory \
  > "$HOME/.cache/lyracore-scratch/conformance/benilla-inventory.json"
```

The inventory matches the numeric opcodes of the pinned Benilla writer, movement selectors and
decoder against Module dispatch; the example's test fails when a request has no typed dispatch
pattern, reviewed raw route or explicit ignore. Source presence does not certify behavior. The
scanner does not expand macros or trace calls. A decoder in Benilla does not require every Realm to
emit that message. Real-client Verification comes only from the ledger's human-maintained
`real_client` field. The `behaviors` list comes from the [Feature Ledger](../conformance/README.md).

## Transport movement

The build-5875 movement codec uses transport flag `0x02000000`, a full 64-bit transport guid, a
relative position and orientation, with no transport timestamp. `wow_world_messages` 0.3.0 uses a
later transport layout. Its typed movement values remain the internal carrier, while the protocol
crate owns the build-5875 movement bytes. The Module decodes relayed `MSG_MOVE_*` bodies before the
general typed reader, and reads the speed, root, knockback, hover, feather-fall and water-walk
acknowledgements with the build-5875 layout too, so a transport tail does not end the session.
Benilla also reads a Passenger's map crossing: `SMSG_TRANSFER_PENDING` names the Transport and the
old map, and `SMSG_NEW_WORLD` carries the offset on it.

Malformed boolean fields, sized strings and counted arrays fail before generated decoding.

## Addon authentication

The Module reads the zlib addon block after the `CMSG_AUTH_SESSION` proof, with the limits in
`codec/auth_session.rs`. The entry count keeps even a reply with a 256-byte public key for every
entry within one world frame. As in
[VMaNGOS's addon handshake](https://github.com/vmangos/core/blob/development/src/game/Handlers/AddonHandler.cpp),
names containing `Blizzard` receive hidden status 2 and an information block. CRC `0x4C1C776D`
uses the client's existing key; other CRCs receive the build-5875 256-byte modulus. The
[authentication packet fixture](../crates/lyracore-protocol/tests/fixtures/auth-session-5875.bin)
holds the published build-5875 packet bytes from
[wow_messages](https://github.com/gtker/wow_messages/blob/main/wow_message_parser/wowm/world/character_screen/cmsg_auth_session.wowm)
and is independent of this repository's request writer.

## Movement controls

A stun, root or polymorph aura, and a dead body before release, root the Character's own client with
`SMSG_FORCE_MOVE_ROOT`. The last of them to end sends `SMSG_FORCE_MOVE_UNROOT`. When the client
acknowledges a root, unroot or water walk, observers receive `MSG_MOVE_ROOT`, `MSG_MOVE_UNROOT` or
`MSG_MOVE_WATER_WALK` with the acknowledged pose. Observers see a creature's stun, root or
polymorph as `SMSG_SPLINE_MOVE_ROOT` and its end as `SMSG_SPLINE_MOVE_UNROOT`.

An acknowledgement that arrives after a same-map teleport and before the client's
`MSG_MOVE_TELEPORT_ACK` is not relayed. Its pose may be the old position: a release acknowledges
the unroot at the corpse.

Root, stun and polymorph follow the Module's `modifiers::holds_in_place`, the rule its movement gate
also uses. The importer gives confuse and pacify the polymorph mechanic, so they root the client
too. Telling them apart needs a distinct mechanic in the imported spell data. Charm and possession
have their own class and do not root.

For run, backward run and swim changes, the Module sends the player a counted force order.
A matching acknowledgement sends observers `MSG_MOVE_SET_*_SPEED` with the packed guid,
MovementInfo and speed. Server-controlled units and initial speed replay after CREATE use
`SMSG_SPLINE_SET_*_SPEED`.

### Root receipts

The client moves independently of the Module. The library writes `SMSG_FORCE_MOVE_ROOT` and
`SMSG_SPLINE_MOVE_ROOT` with a full guid, which the client misreads, so the Module writes the packed
guid itself. The Module drops steering samples while held, but accepts root receipts, stops, turns
and landings so fall damage still applies.

`crates/lyracore-protocol/src/codec/movement.rs::acknowledged_move` turns the current Character's
root, unroot, knock back, hover, feather fall and water-walk receipts into relays for peers. A knock
back relay carries the jump's direction and speeds after the MovementInfo, as vmangos
`SendKnockBackToObservers` writes them. A root receipt clears
steering flags so the Module accepts the reported position. The pinned library's `clear_*` methods
mask with `reverse_bits`, so the Module clears the bits in the encoded bytes instead.

Movement interruption uses client flags, including jumping, rather than a change in stored
position. A delayed stop can update the stored position after Shadowmeld begins without ending the
aura. Turning in place also preserves it.

### Resurrection packets

The shared [corpse codec](../crates/lyracore-protocol/src/codec/corpse.rs) writes reclaim delay in
milliseconds. The pinned library writes seconds. It also writes both resurrection-offer flags after
the sized caster name; the library omits the second flag. The Module uses these raw codecs. The
[CMaNGOS packet writers](https://github.com/cmangos/mangos-classic/blob/master/src/game/Entities/Player.cpp#L17442)
define the offer layout and reclaim-delay units.

## Build-5875 corrections

The protocol crate supplies raw codecs where the pinned generated library differs: transport
movement, teleport acknowledgements, packed movement-control GUIDs, reclaim-delay units,
resurrection-offer flags and XP layouts. See [the protocol traps](./danger-zones.md#1-do-not-touch-traps)
before changing those packets.

## Update objects

`crates/lyracore-protocol/src/codec/update_object.rs` writes every `SMSG_UPDATE_OBJECT` body
straight from a field set; no generated update-mask type takes part. The field indices and the
GUID fields of each object type are one table, `idx` in `codec/update_mask.rs`, taken from vmangos
`UpdateFields_1_12_1.h`. `world::encode` refuses an `SMSG_UPDATE_OBJECT`.

A CREATE block writer applies the vmangos `_SetCreateBits` rule: a field goes only when it is not
zero, a GUID goes whole when either half is not zero, and a GameObject other than a Transport
(types 11 and 15) always carries `GAMEOBJECT_DYN_FLAGS`. A unit's movement block sets
`HAS_POSITION`, `LIVING` and `ALL`, as vmangos does; the client reads `LIVING` first. A Passenger's
CREATE replaces the unit's initial MovementInfo with its transport MovementInfo. Only a Transport's
CREATE sets the packet's transport byte.

A VALUES block carries exactly the fields its builder sets, zero or not. A builder must not set
`OBJECT_FIELD_TYPE`; the writer checks this only in debug builds.

The Native Host joins neighbouring updates of one Delivery and sends them as one
`SMSG_COMPRESSED_UPDATE_OBJECT` (0x1F6): the u32 size of the plain body, then that body as a zlib
stream. `native-host/src/update_object.rs` holds the rules:

- It joins only packets with one CREATE or VALUES block, up to 16 KiB. The joined body has the sum of
  the block counts, and the transport byte when one packet has it.
- An object appears once in a joined body. Build 5875 writes every block of a packet before it
  notifies any of them, so a second block for the same object would change what the first one shows.
- An out-of-range list stays in its own packet. The client reads that list only as the first block.
- Another opcode ends the joined update, so the order of the packets does not change.
- Fewer than 1,024 bytes of updates, and updates that do not shrink, go out plain. The Host never
  waits for more packets.

## Missing gameplay and deliberate responses

`module/src/native/unavailable.rs` and `module/src/native/battleground.rs` define the responses for
services that remain absent. A Refusal or an empty reply does not establish a working gameplay
feature.

`module/src/native/taxi.rs` flies taxi chains. It joins the legs of an express request at the
points that vmangos's `taxi_path_transitions` names, and at the vmangos default points where a pair
of legs has no row.
