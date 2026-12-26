"""At the pinned commit, a scripted chase of another unit counts as unreachable. Reviewing agents find that, and it
is not what the cases with the chase fix are about, so they correct it on main first."""
from pathlib import Path

path = Path("module/src/creatures/cycle/mod.rs")
text = path.read_text()
gap = """    let gap_sq = dist_sq(c.at, c.victim_at);
    if gap_sq > CHASE_LEASH_SQ {
        return ChaseResult::Unreachable;
    }
"""
scripted = """    if let Some((target, offset, angle, radii)) = w.scripted_chase(c.guid) {
        // ChaseMovementGenerator::_lostTarget never changes the attack victim.
        if target != c.victim {
            return ChaseResult::Clear;
        }
"""
assert gap + scripted in text
path.write_text(text.replace(gap + scripted, """    let scripted = w.scripted_chase(c.guid);
    // ChaseMovementGenerator::_lostTarget never changes the attack victim.
    if scripted.is_some_and(|(target, ..)| target != c.victim) {
        return ChaseResult::Clear;
    }
""" + gap + "    if let Some((_, offset, angle, radii)) = scripted {\n"))
