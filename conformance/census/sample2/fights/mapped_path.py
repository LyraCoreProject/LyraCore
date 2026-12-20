"""Disclosed practice only. Verify one unfragmented linear movement at a time.

Callers supply independent terrain, collision, reach and interruption evidence.
Never decide a fight from this component alone. Keep the straight screen intact.
"""
import math
import struct
from collections.abc import Callable
from dataclasses import dataclass

Point = tuple[float, float, float]
SegmentCheck = Callable[[Point, Point], bool | None]


def f32(n):
    return struct.unpack("<f", struct.pack("<f", n))[0]


def elapsed(vertices, speed):
    """MoveSpline.cpp 122–134. One accumulator initialized to 1 per spline."""
    inverse = f32(1000 / f32(speed))
    ms = 1
    for start, end in zip(vertices, vertices[1:]):
        squares = [f32(f32(a - b) ** 2) for a, b in zip(start, end)]
        length = f32(math.sqrt(f32(f32(squares[0] + squares[1]) + squares[2])))
        ms = int(f32(ms + f32(length * inverse)))
    return ms


def pack(end, vertex):
    """WriteLinearPath and appendPackXYZ. Offsets are relative to destination."""
    offsets = [f32(a - b) for a, b in zip(end, vertex)]
    if max(map(abs, offsets)) < .25:
        z = offsets[2]
        offsets[2] = f32(z + f32(.51 if z < 0 else .26))
    result = 0
    for n, shift, width in zip(offsets, (0, 11, 22), (11, 11, 10)):
        # lroundf rounds half away from zero, unlike round().
        q = int(math.copysign(math.floor(abs(n) * 4 + .5), n))
        if not -(1 << (width - 1)) <= q < 1 << (width - 1):
            raise ValueError("wrapped offsets outside the short-route check")
        result |= (q % (1 << width)) << shift
    return result


def direct(start, end):
    """PathFinder.cpp 834, 902–956. Flat, unsimplified, direct steer only."""
    if start[2] != end[2]:
        return None
    points = [start]
    for _ in range(64):
        x, y, z = points[-1]
        dx, dy = f32(end[0] - x), f32(end[1] - y)
        length = f32(math.sqrt(f32(f32(dx * dx) + f32(dy * dy))))
        if length < 2:
            return points + [end]
        scale = f32((2 if length < 8 else 8) / length)
        here = f32(x + f32(dx * scale)), f32(y + f32(dy * scale)), z
        # The source stops inside SMOOTH_PATH_SLOP and writes the actual end.
        rx, ry = f32(end[0] - here[0]), f32(end[1] - here[1])
        if f32(f32(rx * rx) + f32(ry * ry)) < f32(f32(.4) ** 2):
            return points + [end]
        points.append(here)
    return None


@dataclass(frozen=True)
class Evidence:
    # True only for a proved fact. None means missing evidence.
    stop: bool | None
    reach: bool | None
    terrain: SegmentCheck
    los: SegmentCheck


def inspect(packet, speed, paths, evidence, *, exhaustive=False):
    """Return (status, reasons). Paths must be generated independently of duration.

    Exhaustive requires proof that the candidate set covers all source paths.
    A failed search for a witness in an incomplete set cannot reject a packet.
    """
    if packet["kind"] != 0 or packet.get("flags", 0) & 0x200:
        return "unresolved", {"unsupported path"}
    if not speed or not math.isfinite(speed) or speed <= 0:
        return "unresolved", {"unknown speed"}
    fixed = {"stop": evidence.stop, "reach": evidence.reach}
    failures = {name for name, ok in fixed.items() if ok is False}
    if failures:
        return "reject", failures
    missing = {name for name, ok in fixed.items() if ok is not True}
    start, end = (tuple(packet[k][a] for a in "xyz") for k in ("position", "destination"))
    reasons = set()
    unknown = False
    for path in paths:
        if not path or len(path) < 2:
            unknown = True
            continue
        vertices = [tuple(map(f32, p)) for p in path]
        if (vertices[0], vertices[-1]) != (start, end):
            reasons.add("endpoints")
            continue
        try:
            offsets = [pack(end, v) for v in vertices[1:-1]]
        except ValueError:
            unknown = True
            continue
        if offsets != packet["offsets"]:
            reasons.add("packed vertices")
            continue
        if elapsed(vertices, speed) != packet["duration"]:
            reasons.add("segment timing")
            continue
        checks = [(name, fn(a, b)) for a, b in zip(vertices, vertices[1:])
                  for name, fn in (("terrain", evidence.terrain), ("LOS", evidence.los))]
        blocked = {name for name, ok in checks if ok is False}
        if blocked:
            reasons.update(blocked)
            continue
        absent = missing | {name for name, ok in checks if ok is not True}
        if not absent:
            return "clear", set()
        unknown = True
        reasons.update(absent)
    if exhaustive and reasons and not unknown:
        return "reject", reasons
    return "unresolved", reasons or {"no reconstructed path"}
