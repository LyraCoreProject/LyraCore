"""Preserve the entire opening internally. Expose event order without login identities."""
import json
from pathlib import Path


def signals(opening, player):
    for index, opcode, ms, fields in opening:
        if opcode not in (221, 226, 228, 230, 232, 234, 304, 305, 306, 316, 323, 324,
                          330, 377, 501, 588, 590, 592, 766, 767, 768, 772, 794, 815):
            continue
        actor = next((fields[k] for k in ("caster", "attacker", "guid") if k in fields), None)
        role = "unknown" if actor is None else "player" if actor == player else "other"
        yield [index, opcode, ms, role, fields.get("spell")]


def save(path, summaries):
    sides = ("first", "repeat", "candidate")
    report = {side: list(signals(data["opening"], data["caster"]))
              for side, data in zip(sides, summaries, strict=True)}
    Path(path).write_text(json.dumps(report))
