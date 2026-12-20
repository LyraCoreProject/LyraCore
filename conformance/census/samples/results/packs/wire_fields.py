"""Decode retained server bodies for fields absent in an older trace decoder.

The original strict result and raw frames stay intact. The caller must bind the
receiver, normalize GUIDs and compare order, multiplicity and every field.
"""
import math
import struct


def decode(opcode, body):
    body = bytes(body)
    if opcode == 300:
        # Spell.cpp, SupercededSpell::AppendBodyTo, client build 5875.
        old, new = struct.unpack("<HH", body)
        return {"old_spell": old, "new_spell": new}
    if opcode in (482, 499):
        caster, word = struct.unpack("<QI", body)
        return {"caster": caster, "visual" if opcode == 499 else "delay": word}
    if opcode in (226, 228, 230):
        mask, = struct.unpack("<B", body[:1])
        offset = 1 + mask.bit_count()
        counter, speed = struct.unpack("<If", body[offset:])
        if not math.isfinite(speed):
            raise ValueError("nonfinite speed")
        octets = iter(body[1:offset])
        guid = sum(next(octets) << (8 * i) for i in range(8) if mask & (1 << i))
        return {"guid": guid, "counter": counter, "speed": speed}
    raise ValueError(f"unsupported server opcode {opcode}")
