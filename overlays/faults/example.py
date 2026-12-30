# Eight broken guards of native-rules 8506c39e0. An example of a list for faults.py, and the proof that `check` notices faults.
CHANGE = '.on_change(|row| changed(row.map(|row| row.{}))),'
def deaf(table, key): return f'        db.{table}()\n            ' + CHANGE.format(key), f'        db.{table}()\n            .on_change(|row| if !FAULT {{ changed(row.map(|row| row.{key})) }}),'

FAULTS = [
    (1, 'an enemy sees a stealthed trap', 'hunter_trap.rs', '    !hostile || crate::spell::auras_on(ctx, viewer_guid)', '    FAULT || !hostile || crate::spell::auras_on(ctx, viewer_guid)'),
    (2, 'a write to a unit does not reach its held copy', 'aoi/held.rs', '    HELD.with_borrow_mut(|held| held.touch(ctx.timestamp,', '    if FAULT {\n        return;\n    }\n    HELD.with_borrow_mut(|held| held.touch(ctx.timestamp,'),
    (3, 'a leg of the server has no reach in the held copy', 'aoi/held.rs', '                .filter(|leg| leg.dur_ms > 0)\n                .map(|leg| circle(&leg))', '                .filter(|leg| leg.dur_ms > 0 && !FAULT)\n                .map(|leg| circle(&leg))'),
    (4, 'an Aura does not hide a unit in the held copy', 'aoi/held.rs', '                && !crate::spell::auras_on(ctx, unit.guid).any(|aura| aura.veils()),', '                && (FAULT || !crate::spell::auras_on(ctx, unit.guid).any(|aura| aura.veils())),'),
    (5, 'a changed Grant keeps the held list', 'aoi/grants.rs', '    pub(super) fn changed(&mut self, now: Timestamp, key: K) {\n', '    pub(super) fn changed(&mut self, now: Timestamp, key: K) {\n        if FAULT {\n            return;\n        }\n'),
    (6, 'a changed leg keeps the note of its creature', 'creatures/quiet.rs', *deaf('game_creature_spline', 'guid')),
    (7, 'a changed unit keeps the note of its creature', 'creatures/quiet.rs', *deaf('game_world_entity', 'guid')),
    (8, 'a changed EventAI rule keeps the note of its creature', 'creatures/quiet.rs', *deaf('game_creature_ai_rule_state', 'creature_guid')),
]
