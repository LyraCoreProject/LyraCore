//! Independent combat timers from vmangos src/scripts/kalimdor, in UpdateAI order.
use super::{fixed, retry, Action, Condition, Reset};
use lyracore_shared::creature_spell_list::{
    cast_flag::{AURA_NOT_PRESENT, FORCE_CAST, INTERRUPT_PREVIOUS, TRIGGERED},
    select_flag::{IN_LOS, PLAYER},
    SlotTarget::{self, Caster, RandomThreat, RandomThreatNotTop, Victim},
};

const RANDOM: SlotTarget = RandomThreat { select_flags: 0 };
const OTHER_PLAYER: SlotTarget = RandomThreatNotTop {
    select_flags: PLAYER,
};
const VISIBLE_PLAYER: SlotTarget = RandomThreat {
    select_flags: PLAYER | IN_LOS,
};

// ManageTimer and unconditional timer assignments consume even a refused cast.
const fn on_attempt(
    spell: u32,
    target: SlotTarget,
    initial: (u32, u32),
    repeat: (u32, u32),
) -> Action {
    Action {
        reset: Reset::OnAttempt,
        ..retry(spell, target, initial, repeat)
    }
}

// The Barrens, Felwood, Zul'Farrak, Dustwallow Marsh and Darkshore.
const SARILUS: &[Action] = &[
    retry(6490, Caster, (1500, 9000), (9000, 9000)),
    retry(20806, Victim, (3500, 4500), (3500, 4500)),
];
const CURSED_OOZE: &[Action] = &[retry(13483, Caster, (3000, 3000), (60000, 60000))];
const TAINTED_OOZE: &[Action] = &[retry(3335, Caster, (3000, 3000), (60000, 60000))];
const BLY: &[Action] = &[
    fixed(11972, Victim, 5000, 15000),
    fixed(12170, Victim, 8000, 10000),
];
// Shoot follows the ranged swing timer.
const WEEGLI: &[Action] = &[fixed(8858, Victim, 10000, 10000)];
const EMBERSTRIFE: &[Action] = &[
    retry(19983, Victim, (6000, 8000), (6000, 8000)),
    retry(9573, Victim, (8000, 12000), (8000, 12000)),
    retry(8269, Caster, (0, 0), (120500, 120500)).below(60),
];
// Both initial rolls in darkshore.cpp are in milliseconds.
const MURKDEEP: &[Action] = &[
    retry(11971, Victim, (0, 5), (5000, 9000)),
    retry(6533, Victim, (0, 20), (9000, 15000)),
];

// Feralas arena. Invocation uses SendSpellGo and a teleport, outside the cast list.
const MUSHGOG: &[Action] = &[
    retry(22948, RANDOM, (6000, 6000), (7500, 12000)),
    retry(12747, Victim, (2000, 2000), (8000, 12000)),
    retry(21748, Victim, (3500, 3500), (5000, 9000)),
    fixed(8599, Caster, 0, 0).below(20),
];
const RAZZA: &[Action] = &[
    retry(22937, Victim, (5000, 5000), (6000, 6000)),
    retry(16033, Victim, (9000, 9000), (4000, 7000)),
];
const SKARR: &[Action] = &[
    retry(15496, Victim, (7000, 10000), (7000, 10000)),
    retry(15708, Victim, (8000, 12000), (9000, 15000)),
    // feralas.cpp assigns SPELL_KNOCKDOWN the same id as Razza's Chain Lightning.
    retry(16033, Victim, (5000, 7000), (10000, 13000)),
];

// Dire Maul and Maraudon.
// DamageTaken handles the aberration's Mana Burn. The monstrosity summons on death.
// These three AIs also pause their timers while casting and return after one attempt.
const ARCANE_ABERRATION: &[Action] = &[on_attempt(15979, Victim, (0, 400), (2400, 3800))];
const MANA_REMNANT: &[Action] = &[
    on_attempt(14514, Victim, (12000, 23000), (6000, 6000)),
    on_attempt(15659, Victim, (2000, 6000), (6000, 6000)),
];
const RESIDUAL_MONSTROSITY: &[Action] = &[
    on_attempt(13748, Victim, (0, 400), (2400, 3800)),
    on_attempt(22940, Caster, (1000, 2500), (3800, 5200)),
];
// Thrash runs at reset. Whirlwind checks all attackers, Counterspell checks
// a selected mana user's cast and Arcane Blast also clears threat.
const TORTHELDRIN: &[Action] = &[
    retry(22995, Victim, (0, 3000), (13000, 20000)),
    retry(22920, Victim, (15000, 20000), (10000, 15000)),
];
const KALENDRIS: &[Action] = &[
    retry(17146, Victim, (5000, 10000), (9000, 11000)).flags(AURA_NOT_PRESENT),
    retry(22919, Victim, (10000, 20000), (18000, 23000)),
    // Sample victim distance for the movement switch after Mind Blast in dire_maul.
    retry(17287, Victim, (0, 0), (7000, 10000)).within(30),
    retry(7645, OTHER_PLAYER, (20000, 30000), (25000, 35000)),
    retry(22917, Caster, (0, 0), (0, 0)).below(50),
];
const TRAMPLE: Action = on_attempt(5568, Caster, (5000, 9000), (9000, 14000));
// Invocation consumes its cooldown even if the subsequent Entangle fails.
const TENDRIS: &[Action] = &[
    TRAMPLE,
    on_attempt(22916, Victim, (2000, 4000), (12000, 15000)),
    on_attempt(22924, Caster, (9000, 12000), (17000, 22000)),
    fixed(8269, Caster, 0, 0).flags(TRIGGERED | FORCE_CAST | AURA_NOT_PRESENT),
    on_attempt(22994, Victim, (0, 0), (10000, 15000)),
];
// Sacrifice excludes totems before selection and rejects pets afterwards.
const ZEVRIM: &[Action] = &[on_attempt(22478, Caster, (5000, 9000), (20000, 26000))];
// The eye summon and portal teleport use SendSpellGo.
const IMMOL_THAR: &[Action] = &[
    TRAMPLE,
    on_attempt(16128, Victim, (2000, 4000), (8000, 12000)),
];
const CELEBRAS: &[Action] = &[
    fixed(21807, RANDOM, 8000, 8000),
    fixed(12747, Victim, 2000, 20000),
    fixed(21968, Caster, 30000, 20000).flags(INTERRUPT_PREVIOUS),
];
const KROMCRUSH: &[Action] = &[
    retry(22859, Victim, (7000, 13000), (15000, 20000)),
    retry(19134, Victim, (10000, 10000), (30000, 35000)),
    fixed(22857, Caster, 0, 0).below(25),
];

// Silithus and Ahn'Qiraj.
const ROMANKHAN: &[Action] = &[
    retry(23774, RANDOM, (8000, 12000), (6000, 10000)),
    retry(23772, Caster, (3000, 5000), (3000, 5000)),
    retry(23773, Caster, (1, 1), (1000, 1000)),
];
const SAURFANG: &[Action] = &[
    retry(24573, Victim, (1000, 15000), (11000, 20000)),
    retry(16044, Victim, (3000, 9000), (9000, 21000)),
    retry(15749, Victim, (0, 4000), (4000, 12000)),
    retry(14100, Victim, (4000, 12000), (30000, 40000)),
];
// Impale depends on nearby guardians answering the call for help.
const VEKNISS_GUARDIAN: &[Action] = &[retry(8599, Caster, (0, 0), (0, 0)).below(30)];
// Mind Blast takes the first eligible player in threat order.
const MINDSLAYER: &[Action] = &[
    retry(26044, VISIBLE_PLAYER, (12000, 15000), (12000, 15000)),
    retry(26048, VISIBLE_PLAYER, (5000, 5000), (9000, 12000)),
    retry(26079, VISIBLE_PLAYER, (10000, 10000), (10000, 10000)),
];
// The twins also coordinate teleports and combat pauses. Uppercut
// selects the last melee attacker and Double Attack needs aura maintenance.
const VEKNILASH: &[Action] = &[
    retry(802, Caster, (10000, 15000), (10000, 15000)),
    retry(26613, Victim, (8000, 18000), (8000, 18000)),
];
const VEKLOR: &[Action] = &[retry(804, Caster, (7000, 10000), (7000, 10000))];
const TWINS_BUG: &[Action] = &[
    retry(6016, Victim, (5000, 5000), (5000, 9000)),
    retry(26050, Victim, (6000, 6000), (6000, 12000)),
];
// Vengeance depends on the other gladiator's death.
const GLADIATOR: &[Action] = &[
    retry(5568, Victim, (4000, 4000), (4000, 6000)),
    retry(10966, Victim, (9000, 9000), (10000, 15000)),
];
const NEEDLER: &[Action] = &[retry(20684, Victim, (6000, 12000), (8000, 8000))];
// Consume tracks a victim across damage, healing and release.
const FLESH_HUNTER: &[Action] = &[
    retry(25424, RANDOM, (3000, 3000), (3000, 3000)),
    retry(3391, Victim, (5000, 5000), (5000, 6999)),
];
// Weakness hits control Strength of Ossirian. The random delays use rand() % 10000.
const OSSIRIAN: &[Action] = &[
    retry(25195, Victim, (30000, 30000), (10000, 19999)),
    retry(25176, Caster, (0, 0), (0, 0)).when(Condition::InitiallyDormant),
    retry(25188, Caster, (25000, 25000), (25000, 34999)),
    retry(25189, Victim, (20000, 20000), (15000, 15000)),
];
const MOAM: &[Action] = &[
    fixed(25672, Victim, 0, 0),
    fixed(25684, Caster, 0, 0).flags(TRIGGERED),
    fixed(25685, Caster, 0, 0),
    retry(15550, Victim, (11000, 13000), (11000, 13000)),
    retry(18941, Caster, (8000, 13000), (8000, 13000)),
    fixed(25754, Caster, 6000, 6000),
];
// The spell places the trap, and the successful cast arms cleanup in ruins.rs.
const KURINNAXX: &[Action] = &[
    retry(25646, Victim, (8000, 8000), (8000, 8000)),
    retry(26524, Caster, (8000, 8000), (8000, 8000)).flags(TRIGGERED),
    retry(25814, Caster, (11000, 11000), (11000, 11000)),
    retry(3391, Caster, (16000, 16000), (16000, 16000)),
];
// Both phases use Stinger Spray. The larva summon follows a successful Paralyze.
// Poison Stinger, Lash and Thrash are phase-specific. Frenzy uses inclusive <= 20%.
const AYAMISS: &[Action] = &[
    retry(25725, RANDOM, (10000, 10000), (15000, 15000)),
    retry(25749, Victim, (10000, 10000), (10000, 15000)),
];
// Thunderclap checks distance to self. Enrage runs on damage and Tuubid controls targeting.
const QIRAJI_WARRIOR: &[Action] = &[
    retry(15588, Victim, (6000, 12000), (6000, 6000)),
    retry(10966, Victim, (10000, 15000), (10000, 10000)),
];
// Attack Order also clears the previous mark and directs the group.
const TUUBID: &[Action] = &[
    retry(26350, Victim, (8000, 8000), (10000, 10000)),
    retry(24317, Caster, (6000, 6000), (15000, 15000)),
];
// Wyvern Sting stops when the health or time limit activates Berserk.
const HUHURAN: &[Action] = &[
    retry(26051, Caster, (25000, 35000), (25000, 35000)).flags(AURA_NOT_PRESENT),
    retry(26180, Victim, (18000, 28000), (15000, 32000)),
    retry(26050, Victim, (8000, 8000), (5000, 10000)),
    retry(26053, RANDOM, (10000, 20000), (12000, 24000)),
    retry(26068, Caster, (300000, 300000), (1, 1))
        .flags(AURA_NOT_PRESENT)
        .when(Condition::ReplaceAtHealthOrTimeout {
            pct: 31,
            slot: 1,
            text: 4428,
        }),
];
// Web and worm waves use coordinated timers.
const FANKRISS: &[Action] = &[retry(25646, Victim, (4000, 8000), (4000, 8000))];
// Devouring another bug and death effects need the trio's encounter state.
const KRI: &[Action] = &[
    retry(19983, Victim, (4000, 8000), (5000, 12000)),
    retry(25812, Caster, (8000, 10000), (8000, 14000)),
    retry(3391, Caster, (4000, 7000), (2000, 8000)),
];
// Include the full whirlwind duration before the next cooldown. Threat switches,
// Cleave and the guard's Knockback depend on the active phase.
const SARTURA: &[Action] = &[retry(26083, Caster, (8000, 12000), (20000, 25000))];
// Whirlwind lasts 8 seconds and the next one follows 2 to 6 seconds after it ends.
const ROYAL_GUARD: &[Action] = &[
    retry(26038, Caster, (8000, 10000), (10000, 14000)),
    retry(19813, Victim, (6000, 12000), (8000, 14000)),
];
// Fear also wipes threat. Heal chooses between Yauj and injured allies.
const YAUJ: &[Action] = &[
    retry(19408, Caster, (10000, 20000), (20000, 20000)),
    retry(24213, Victim, (4000, 9000), (12000, 20000)),
];
// Field Duty, silithus.cpp. Failed heals retry on the next combat update.
const MEROK: &[Action] = &[retry(15982, Victim, (12000, 12000), (12000, 12000))];
const SHAI: &[Action] = &[retry(17138, Victim, (12000, 12000), (12000, 12000))];
// At camp, Charge picks the first player in threat order between 5 and 30 yards.
const HUNTER_KILLER: &[Action] = &[
    fixed(15588, Victim, 17000, 20000),
    retry(25821, Victim, (15000, 20000), (30000, 35000)).require_target(),
    on_attempt(11427, Victim, (4000, 8000), (5000, 12000)),
    on_attempt(25815, Victim, (5000, 10000), (58000, 63000)),
];
// Patch 1.10 and later.
const SPAWN_OF_FANKRISS: &[Action] = &[fixed(26662, Caster, 10000, 0).flags(TRIGGERED)];

pub(super) fn actions(entry: u32) -> Option<&'static [Action]> {
    Some(match entry {
        3986 => SARILUS,
        7086 => CURSED_OOZE,
        7092 => TAINTED_OOZE,
        7604 => BLY,
        7607 => WEEGLI,
        10321 => EMBERSTRIFE,
        4490 => &[], // Grenka only flees below 15% health.
        10323 => MURKDEEP,
        11447 => MUSHGOG,
        11480 => ARCANE_ABERRATION,
        11483 => MANA_REMNANT,
        11484 => RESIDUAL_MONSTROSITY,
        11486 => TORTHELDRIN,
        11487 => KALENDRIS,
        11489 => TENDRIS,
        11490 => ZEVRIM,
        11496 => IMMOL_THAR,
        11497 => RAZZA,
        11498 => SKARR,
        12225 => CELEBRAS,
        14325 => KROMCRUSH,
        14720 => SAURFANG,
        14862 => ROMANKHAN,
        15233 => VEKNISS_GUARDIAN,
        15246 => MINDSLAYER,
        15275 => VEKNILASH,
        15276 => VEKLOR,
        15316 | 15317 => TWINS_BUG,
        15324 => GLADIATOR,
        15335 => FLESH_HUNTER,
        15339 => OSSIRIAN,
        15340 => MOAM,
        15344 => NEEDLER,
        15348 => KURINNAXX,
        15369 => AYAMISS,
        15387 => QIRAJI_WARRIOR,
        15392 => TUUBID,
        15509 => HUHURAN,
        15510 => FANKRISS,
        15511 => KRI,
        15516 => SARTURA,
        15543 => YAUJ,
        15613 => MEROK,
        15615 => SHAI,
        15620 => HUNTER_KILLER,
        15630 => SPAWN_OF_FANKRISS,
        15984 => ROYAL_GUARD,
        _ => return None,
    })
}

impl super::Named {
    pub(super) fn update_silithus<W: super::SpellListSink>(
        self,
        w: &mut W,
        caster: &super::ListCaster,
        timers: &mut super::ListTimers,
        now: u64,
    ) {
        let delay = |w: &W, (min, max): (u32, u32)| {
            if self.entry == 14720 {
                super::rolled(w, (min / 1000, max / 1000)) * 1000
            } else {
                super::rolled(w, (min, max))
            }
        };
        if timers.ready_ms.len() != self.actions.len() {
            timers.ready_ms = self
                .actions
                .iter()
                .map(|a| now + delay(w, a.slot.initial_ms))
                .collect();
        }
        for (index, &action) in self.actions.iter().enumerate() {
            let spell = action.slot.spell_id;
            if spell == 23773 && (self.max_mana == 0 || self.mana != self.max_mana) {
                timers.ready_ms[index] = now + 1;
                continue;
            }
            if now <= timers.ready_ms[index] {
                continue;
            }
            let started = if spell == 23774 {
                // Shock rolls among all attackers before rejecting non-players.
                let mut attackers = w.list_threat(caster.guid, &action.slot);
                attackers.retain(|u| super::super::meets_selection(w, caster, u, 0));
                if attackers.is_empty() {
                    continue;
                }
                let target = attackers[w.list_roll() as usize % attackers.len()];
                if !target.is_character {
                    timers.ready_ms[index] = now + 1000;
                    continue;
                }
                let mut shock = caster.clone();
                shock.victim = target.guid;
                let mut aimed = action;
                aimed.slot.target = Victim;
                super::cast(w, &shock, aimed, timers, now)
            } else {
                if matches!(spell, 23772 | 23773) {
                    w.clear_romankhan_hits(caster.guid);
                }
                super::cast(w, caster, action, timers, now)
            };
            if started {
                timers.ready_ms[index] = now + delay(w, action.slot.repeat_ms);
            }
        }
    }

    pub(super) fn update_tendris<W: super::SpellListSink>(
        self,
        w: &mut W,
        caster: &super::ListCaster,
        timers: &mut super::ListTimers,
        now: u64,
    ) {
        for (i, &action) in self.actions.iter().enumerate() {
            if action.slot.spell_id == 8269 {
                if crate::creatures::ai::hp_pct_below(self.health, self.max_health, 30) {
                    super::cast(w, caster, action, timers, now);
                }
                continue;
            }
            // ManageTimer uses timer < diff. A nearby victim leaves invocation ready.
            if now <= timers.ready_ms[i] {
                continue;
            }
            if action.slot.spell_id == 22994 && !w.tendris_invoke(caster) {
                continue;
            }
            timers.ready_ms[i] = now + super::rolled(w, action.slot.repeat_ms);
            super::cast(w, caster, action, timers, now);
        }
    }

    pub(super) fn update_murkdeep<W: super::SpellListSink>(
        self,
        w: &mut W,
        caster: &super::ListCaster,
        timers: &mut super::ListTimers,
        now: u64,
    ) {
        // The last slot is consumed once per engagement, even if fleeing is prevented.
        let flee = self.actions.len();
        if timers.ready_ms.len() != flee + 1 {
            timers.ready_ms = self
                .actions
                .iter()
                .map(|a| now + super::rolled(w, a.slot.initial_ms))
                .collect();
            timers.ready_ms.push(0);
        }
        let elapsed = now.saturating_sub(timers.next_pass_ms);
        timers.next_pass_ms = now;
        if timers.ready_ms[flee] == 0
            && crate::creatures::ai::hp_pct_below(self.health, self.max_health, 15)
        {
            timers.ready_ms[flee] = u64::MAX;
            for due in &mut timers.ready_ms[..flee] {
                *due += elapsed;
            }
            w.flee_with_emote(caster.guid);
            return;
        }
        for (i, &action) in self.actions.iter().enumerate() {
            // UpdateAI uses timer < diff. Equality counts down to zero.
            if now <= timers.ready_ms[i] {
                continue;
            }
            if action.slot.spell_id == 11971 && w.list_aura_stacks(caster.victim, 11971) >= 5 {
                timers.ready_ms[i] = now + 5000;
            } else if super::cast(w, caster, action, timers, now) {
                timers.ready_ms[i] = now + super::rolled(w, action.slot.repeat_ms);
            }
        }
    }

    /// Sartura and her guards share the threat switch clock. Only guards use Knockback.
    pub(super) fn update_whirlwind<W: super::SpellListSink>(
        self,
        w: &mut W,
        caster: &super::ListCaster,
        timers: &mut super::ListTimers,
        now: u64,
    ) {
        let whirlwind = self.actions[0];
        let guard = self.entry == 15984;
        let duration = if guard { 8000 } else { 15000 };
        let knockback = ROYAL_GUARD[1];
        if timers.ready_ms.len() != 4 {
            timers.ready_ms = vec![
                now + super::rolled(w, whirlwind.slot.initial_ms),
                0,
                now + super::rolled(w, (5000, 7500)),
                if guard {
                    now + super::rolled(w, knockback.slot.initial_ms)
                } else {
                    0
                },
            ];
        }
        if timers.ready_ms[1] != 0 {
            // While spinning, switch to a random target every 1 to 2 seconds.
            if now > timers.ready_ms[2] {
                w.assign_random_threat(caster);
                timers.ready_ms[2] = now + super::rolled(w, (1000, 2000));
            }
            if now >= timers.ready_ms[1] {
                timers.ready_ms[1] = 0;
                let repeat = super::rolled(w, whirlwind.slot.repeat_ms);
                timers.ready_ms[0] = now + repeat - duration;
                timers.ready_ms[2] = now + super::rolled(w, (3000, 7000));
            }
            return;
        }
        if now > timers.ready_ms[0] && super::cast(w, caster, whirlwind, timers, now) {
            w.assign_random_threat(caster);
            timers.ready_ms[1] = now + duration;
            timers.ready_ms[2] = now + super::rolled(w, (1000, 2000));
        }
        if now > timers.ready_ms[2] {
            w.assign_random_threat(caster);
            timers.ready_ms[2] = now + super::rolled(w, (3000, 7000));
        }
        if guard && now > timers.ready_ms[3] {
            // CanReachWithMeleeAutoAttack gates the attempt; a refusal retries next update.
            let reach = super::ListSlot {
                cast_flags: lyracore_shared::creature_spell_list::cast_flag::ONLY_IN_MELEE
                    | FORCE_CAST,
                ..knockback.slot
            };
            if w.list_slot_allows(caster, &reach, caster.victim)
                && super::cast(w, caster, knockback, timers, now)
            {
                timers.ready_ms[3] = now + super::rolled(w, knockback.slot.repeat_ms);
            }
        }
    }

    pub(in crate::creatures::cycle::spell_list) fn mindslayer(self) -> bool {
        self.entry == 15246
    }

    pub(super) fn update_moam<W: super::SpellListSink>(
        self,
        w: &mut W,
        caster: &super::ListCaster,
        timers: &mut super::ListTimers,
        now: u64,
    ) {
        use crate::creatures::ahnqiraj::{leave_stone, ENERGIZE, STONE_MS};
        let attacks = &MOAM[3..];
        if timers.ready_ms.len() != 5 {
            timers.ready_ms = vec![now + STONE_MS, 0];
            timers.ready_ms.extend(
                attacks
                    .iter()
                    .map(|a| now + super::rolled(w, a.slot.initial_ms)),
            );
        }
        // Keep the entry time while stunned so a death callback between
        // passes can shift all three deadlines once, by the exact pause.
        // Energize's stun suspends swings and movement while the engagement
        // remains indexed for updates. Its aura may expire before this pass.
        let stone = w.list_unit_has_aura(caster.guid, ENERGIZE);
        if stone && self.mana < self.max_mana && now < timers.ready_ms[0] {
            return;
        }
        if stone || timers.ready_ms[1] != 0 {
            if let Some(victim) = leave_stone(&mut timers.ready_ms, timers.next_pass_ms, now) {
                w.resume_moam(caster.guid, victim);
            }
            return;
        }
        if self.mana >= 25000 && super::cast(w, caster, MOAM[0], timers, now) {
            w.list_text(caster.guid, 11473);
        }
        if now >= timers.ready_ms[0] {
            let summoned = super::cast(w, caster, MOAM[1], timers, now);
            let energized = super::cast(w, caster, MOAM[2], timers, now);
            if energized {
                timers.next_pass_ms = now;
                timers.ready_ms[0] = now + STONE_MS;
                timers.ready_ms[1] = caster.victim;
                if summoned {
                    w.list_text(caster.guid, 11474);
                }
                // Drain Mana consumes its timer even when the stun blocks it.
                if now > timers.ready_ms[4] {
                    timers.ready_ms[4] = now + 6000;
                }
                return;
            }
        }
        for (i, action) in attacks.iter().enumerate() {
            if now > timers.ready_ms[i + 2]
                && (super::cast(w, caster, *action, timers, now)
                    || action.reset == Reset::OnAttempt)
            {
                timers.ready_ms[i + 2] = now + super::rolled(w, action.slot.repeat_ms);
            }
        }
    }

    pub(super) fn cast_started<W: super::SpellListSink>(self, w: &mut W, guid: u64, spell: u32) {
        match (self.entry, spell) {
            (15233, 8599) => w.list_text(guid, 10645),
            (15509, 26051) => w.list_text(guid, 7797),
            (15369, 25725) => w.paralyzed(guid),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::Named;
    use super::*;

    #[test]
    fn kalimdor_entries_preserve_update_order() {
        let cases: &[(u32, &[u32])] = &[
            (3986, &[6490, 20806]),
            (7086, &[13483]),
            (7092, &[3335]),
            (7604, &[11972, 12170]),
            (7607, &[8858]),
            (10321, &[19983, 9573, 8269]),
            (10323, &[11971, 6533]),
            (11447, &[22948, 12747, 21748, 8599]),
            (11480, &[15979]),
            (11483, &[14514, 15659]),
            (11484, &[13748, 22940]),
            (11486, &[22995, 22920]),
            (11487, &[17146, 22919, 17287, 7645, 22917]),
            (11489, &[5568, 22916, 22924, 8269, 22994]),
            (11490, &[22478]),
            (11496, &[5568, 16128]),
            (11497, &[22937, 16033]),
            (11498, &[15496, 15708, 16033]),
            (12225, &[21807, 12747, 21968]),
            (14325, &[22859, 19134, 22857]),
            (14720, &[24573, 16044, 15749, 14100]),
            (14862, &[23774, 23772, 23773]),
            (15233, &[8599]),
            (15246, &[26044, 26048, 26079]),
            (15275, &[802, 26613]),
            (15276, &[804]),
            (15316, &[6016, 26050]),
            (15317, &[6016, 26050]),
            (15324, &[5568, 10966]),
            (15335, &[25424, 3391]),
            (15339, &[25195, 25176, 25188, 25189]),
            (15340, &[25672, 25684, 25685, 15550, 18941, 25754]),
            (15344, &[20684]),
            (15348, &[25646, 26524, 25814, 3391]),
            (15369, &[25725, 25749]),
            (15387, &[15588, 10966]),
            (15392, &[26350, 24317]),
            (15509, &[26051, 26180, 26050, 26053, 26068]),
            (15510, &[25646]),
            (15511, &[19983, 25812, 3391]),
            (15516, &[26083]),
            (15543, &[19408, 24213]),
            (15613, &[15982]),
            (15615, &[17138]),
            (15620, &[15588, 25821, 11427, 25815]),
            (15630, &[26662]),
            (15984, &[26038, 19813]),
        ];
        for &(entry, spells) in cases {
            let rotation = Named::for_entry(entry, 100, 100, || 4.0).unwrap().actions;
            assert!(
                rotation
                    .iter()
                    .map(|a| a.slot.spell_id)
                    .eq(spells.iter().copied()),
                "{entry}"
            );
        }
        assert!(actions(0).is_none());
    }

    #[test]
    fn kalimdor_casts_keep_health_gates_retries_and_one_shots() {
        let frenzy = actions(10321).unwrap()[2];
        assert_eq!(frenzy.below_pct, Some(60));
        assert_eq!(frenzy.reset, Reset::OnSuccess);
        assert_eq!(frenzy.slot.repeat_ms, (120500, 120500));
        for (entry, threshold, reset) in [
            (11447, 20, Reset::OnAttempt),
            (11487, 50, Reset::OnSuccess),
            (14325, 25, Reset::OnAttempt),
            (15233, 30, Reset::OnSuccess),
        ] {
            let action = actions(entry).unwrap().last().unwrap();
            assert_eq!(action.below_pct, Some(threshold));
            assert_eq!(action.reset, reset);
            assert_eq!(action.slot.target, Caster);
            assert_eq!(action.slot.repeat_ms, (0, 0));
        }
        for entry in [11480, 11483, 11484, 11489, 11490, 11496, 15620] {
            for action in actions(entry).unwrap() {
                let reset = if action.slot.spell_id == 25821 {
                    Reset::WithTarget
                } else {
                    Reset::OnAttempt
                };
                assert_eq!(action.reset, reset, "{entry}");
            }
        }
        for (entry, first, repeat) in [
            (15516, (8000, 12000), (20000, 25000)),
            (15984, (8000, 10000), (10000, 14000)),
        ] {
            let whirlwind = actions(entry).unwrap()[0];
            assert_eq!(whirlwind.reset, Reset::OnSuccess);
            assert_eq!(whirlwind.slot.initial_ms, first);
            assert_eq!(whirlwind.slot.repeat_ms, repeat);
        }
        let trap = actions(15348).unwrap()[1];
        assert_eq!(trap.reset, Reset::OnSuccess);
        assert_eq!(trap.slot.cast_flags, TRIGGERED);
        assert_eq!(trap.slot.repeat_ms, (8000, 8000));
        let enrage = &actions(15630).unwrap()[0].slot;
        assert_eq!(enrage.initial_ms, (10000, 10000));
        assert_eq!(enrage.repeat_ms, (0, 0));
        assert_eq!(enrage.cast_flags, TRIGGERED);
    }

    #[test]
    fn kalimdor_casts_distinguish_threat_filters_and_self_targets() {
        assert_eq!(actions(11483).unwrap()[0].slot.target, Victim);
        assert_eq!(actions(11490).unwrap()[0].slot.target, Caster);
        assert_eq!(actions(15339).unwrap()[2].slot.repeat_ms, (25000, 34999));
        let paralyze = actions(15369).unwrap()[0];
        assert_eq!(paralyze.slot.target, RandomThreat { select_flags: 0 });
        assert_eq!(paralyze.reset, Reset::OnSuccess);
        assert_eq!(paralyze.slot.repeat_ms, (15000, 15000));
        let huhuran = actions(15509).unwrap();
        assert_eq!(huhuran[0].slot.cast_flags, AURA_NOT_PRESENT);
        assert_eq!(huhuran[3].slot.target, RandomThreat { select_flags: 0 });
        let celebras = actions(12225).unwrap();
        assert_eq!(celebras[0].slot.target, RandomThreat { select_flags: 0 });
        assert_eq!(celebras[1].slot.target, Victim);
        assert_eq!(celebras[2].slot.target, Caster);
        assert_eq!(celebras[2].slot.cast_flags, INTERRUPT_PREVIOUS);
        assert_eq!(
            actions(11487).unwrap()[3].slot.target,
            RandomThreatNotTop {
                select_flags: PLAYER
            }
        );
        for action in actions(15246).unwrap() {
            assert_eq!(
                action.slot.target,
                RandomThreat {
                    select_flags: PLAYER | IN_LOS
                }
            );
        }
        assert_eq!(actions(15392).unwrap()[1].slot.target, Caster);
    }
}
