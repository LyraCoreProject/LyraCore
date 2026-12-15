"""Print ordered JSONL from a wire trace or a raw [direction, opcode, bytes] sidecar.

Use the harness trace for decoded CREATEs. Raw packets supplement fields that the
harness omits. Unparsed bodies retain a digest, never their contents.
"""
import argparse
import hashlib
import json
from pathlib import Path
import struct


def unwrap(field):
    if isinstance(field, list):
        return [unwrap(value) for value in field]
    if isinstance(field, dict):
        if "type" in field and "value" in field:
            return unwrap(field["value"])
        return {key: unwrap(value) for key, value in field.items()}
    return field


def raw_fields(direction, opcode, body):
    if direction == "client":
        if opcode in (61, 618):
            return {"guid": struct.unpack("<Q", body)[0]}
        if opcode == 252:
            if body:
                raise ValueError("CMSG_COMPLETE_CINEMATIC must be empty")
            return {}
    elif direction == "server":
        if opcode == 295:
            kind, mask = struct.unpack("<BI", body)
            return {"class": kind, "item_sub_class_mask": mask}
        if opcode == 250:
            return {"sequence": struct.unpack("<I", body)[0]}
        if opcode == 566:
            return dict(zip(("map", "x", "y", "z", "orientation"), struct.unpack("<I4f", body)))
        if opcode == 706:
            world, zone, count = struct.unpack_from("<IIH", body)
            states = list(struct.iter_unpack("<Ii", body[10:]))
            if count != len(states):
                raise ValueError("world state count mismatch")
            return {"map": world, "zone": zone, "states": states}
        if opcode == 756:
            return dict(zip(("type", "grade", "sound", "change"), struct.unpack("<IfIB", body)))
        if opcode == 298:
            flag, count = struct.unpack_from("<BH", body)
            end = 3 + 4 * count
            spells = list(struct.iter_unpack("<HH", body[3:end]))
            cooldown_count = struct.unpack_from("<H", body, end)[0]
            cooldowns = list(struct.iter_unpack("<HHHII", body[end + 2:]))
            if cooldown_count != len(cooldowns):
                raise ValueError("cooldown count mismatch")
            return {"flag": flag, "spells": spells, "cooldowns": cooldowns}
        if opcode == 150 and body[:1] == b"\x0a":
            size = struct.unpack_from("<I", body, 13)[0]
            if size < 1 or len(body) != 18 + size or body[-2] != 0:
                raise ValueError("invalid system message")
            return {"message_sha256": hashlib.sha256(body[17:-2]).hexdigest()}
    return {"bytes": len(body), "sha256": hashlib.sha256(body).hexdigest()}


def packets(path):
    with path.open(encoding="utf8") as stream:
        first = next((line for line in stream if line.strip()), "")
        stream.seek(0)
        if first.lstrip().startswith("{"):
            for packet in json.load(stream)["packets"]:
                yield {**packet, "fields": unwrap(packet.get("fields", {}))}
        else:
            for line in stream:
                if line.strip():
                    direction, opcode, data = json.loads(line)
                    yield {"direction": direction, "opcode": opcode,
                           "fields": raw_fields(direction, opcode, bytes(data))}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("trace", type=Path)
    args = parser.parse_args()
    for index, packet in enumerate(packets(args.trace)):
        print(json.dumps({**packet, "index": index}, separators=(",", ":")))
