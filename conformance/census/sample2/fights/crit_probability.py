"""Exact arithmetic for crit-decision.md. The caller verifies complete exposure."""

from ctypes import c_float
from fractions import Fraction


def crit_slots(*, weapon, defense, attacker_bonus, victim_bonus, standing, earlier_slots):
    """Melee NPC against a player, bonuses in percentage points.

    Pass effective skills, including skill modifiers. Count earlier bands
    after eligibility, including the attack direction. A forced sitting crit
    precedes avoidance and has no miss band on these white attacks.
    """
    if not 0 <= earlier_slots <= 10000:
        raise ValueError("invalid occupied slot count")
    if not isinstance(standing, bool):
        raise ValueError("missing or invalid stance")
    if not standing:
        return 10000
    # Unit.cpp 2552–2594 adds each modifier as a C++ float. SpellCaster.cpp
    # 511 and 683–693 convert to integer slots only after the skill bonus.
    base = c_float(5 + attacker_bonus).value
    adjusted = c_float(base + victim_bonus).value
    skill = c_float((weapon - defense) * c_float(0.04).value).value
    chance = max(0, c_float(adjusted + skill).value)
    return min(int(c_float(chance * 100).value), 10000 - earlier_slots)


def two_sided(slots, observed):
    """Return expected count and inclusive two-sided p as exact fractions."""
    if not slots or not 0 <= observed <= len(slots):
        raise ValueError("missing attempts or invalid crit count")
    # Integer weights, common denominator 10000**N. No tail subtraction.
    mass = [1]
    for k in slots:
        if not isinstance(k, int) or not 0 <= k <= 10000:
            raise ValueError("invalid crit slot count")
        mass.append(0)
        for i in range(len(mass) - 1, 0, -1):
            mass[i] = mass[i] * (10000 - k) + mass[i - 1] * k
        mass[0] *= 10000 - k
    tail = min(sum(mass[:observed + 1]), sum(mass[observed:]))
    return Fraction(sum(slots), 10000), min(Fraction(1), Fraction(2 * tail, 10000 ** len(slots)))
