//! Eastern Kingdoms ScriptedAI combat timers in UpdateAI order, in milliseconds.
//! Spawn, death and encounter callbacks are separate from these engagement timers.
use super::{fixed, retry, Action, Condition};
use lyracore_shared::creature_spell_list::{
    cast_flag::{AURA_NOT_PRESENT, TRIGGERED},
    select_flag::PLAYER,
    SlotTarget::{self, Caster, RandomThreat, RandomThreatNotTop, Victim},
};

const RANDOM: SlotTarget = RandomThreat { select_flags: 0 };
const RANDOM_PLAYER: SlotTarget = RandomThreat {
    select_flags: PLAYER,
};
const OTHER: SlotTarget = RandomThreatNotTop { select_flags: 0 };
// UpdateAI checks these casts on every update. Zero repeat means a one-shot.
const NEXT_UPDATE: (u32, u32) = (1, 1);

const fn on_attempt(
    spell: u32,
    target: SlotTarget,
    initial: (u32, u32),
    repeat: (u32, u32),
) -> Action {
    let mut action = retry(spell, target, initial, repeat);
    action.reset = super::Reset::OnAttempt;
    action
}

// Demetria shares one cooldown between friendly and offensive Dispel Magic.
const DEMETRIA: &[Action] = &[
    retry(16592, Caster, (0, 0), NEXT_UPDATE).flags(AURA_NOT_PRESENT),
    retry(17194, Victim, (3000, 3000), (4000, 5000)),
    retry(17146, RANDOM, (9000, 9000), (18000, 24000)),
    retry(17165, RANDOM, (15000, 15000), (15000, 18000)),
    retry(14515, OTHER, (6000, 6000), (20000, 25000)),
    retry(
        17201,
        SlotTarget::ControlledFriend { radius_yd: 15 },
        (0, 0),
        (6000, 6000),
    ),
    retry(13704, Caster, (0, 0), (0, 0)).when(Condition::HealthBelow(30)),
];

// Scarlet Monastery and Wetlands
const LOKSEY: &[Action] = &[
    fixed(17164, Caster, 0, 0),
    fixed(6742, Caster, 20000, 20000),
];
// boss_interrogator_vishas yells once at 60% and once at 30% before Shadow Word: Pain.
const VISHAS: &[Action] = &[
    fixed(0, Caster, 0, 0).when(Condition::SayAtHealth {
        pct: 60,
        text: 6206,
    }),
    fixed(0, Caster, 0, 0).when(Condition::SayAtHealth {
        pct: 30,
        text: 6207,
    }),
    on_attempt(2767, Victim, (5000, 5000), (5000, 15000)),
];
const SLIMS_FRIEND: &[Action] = &[
    retry(7992, Victim, (5000, 8900), (8400, 15300)).flags(AURA_NOT_PRESENT),
    retry(15582, Victim, (500, 500), (2100, 5600)),
];

// Searing Gorge, npc_obsidionAI. Both timers reset only on a successful cast.
const OBSIDION: &[Action] = &[
    retry(12734, Victim, (8000, 8000), (8000, 8000)),
    retry(10101, Victim, (12000, 12000), (12000, 12000)),
];

// Blackrock Depths and Blackrock Spire
const GRIZZLE: &[Action] = &[
    fixed(6524, Caster, 12000, 8000),
    retry(8269, Caster, (0, 0), (15000, 15000)).below(51),
];
const DOOMREL: &[Action] = &[
    fixed(15245, Victim, 10000, 12000),
    fixed(12742, RANDOM, 18000, 25000),
    fixed(12493, Victim, 5000, 45000),
    fixed(13787, Caster, 16000, 300000),
    fixed(15092, Caster, 0, 0)
        .when(Condition::HealthAtMost(50))
        .flags(TRIGGERED),
];
const OMOKK: &[Action] = &[
    fixed(24375, Caster, 15000, 14000),
    fixed(18368, Victim, 10000, 10000),
    fixed(18106, Victim, 14000, 18000),
    fixed(24317, Victim, 2000, 25000),
    fixed(20686, Caster, 18000, 12000),
    fixed(22356, Caster, 24000, 18000),
];
const VOONE: &[Action] = &[
    fixed(15618, Victim, 8000, 6000),
    fixed(15284, Victim, 14000, 12000),
    fixed(10966, Victim, 20000, 14000),
    fixed(15708, Victim, 12000, 10000),
    fixed(15615, Victim, 32000, 16000),
    fixed(16075, Victim, 1000, 8000),
];
const DOOMGRIP: &[Action] = &[
    // The script explicitly passes GetVictim() even for the potion.
    fixed(15504, Victim, 0, 15000).below(51),
    fixed(11971, Victim, 1000, 10000),
];
const WYRMTHALAK: &[Action] = &[
    fixed(11130, Caster, 20000, 20000),
    fixed(23511, Caster, 2000, 10000),
    fixed(20691, Victim, 6000, 7000),
    fixed(20686, Caster, 12000, 14000),
];
const VETERAN: &[Action] = &[
    retry(15749, RANDOM, (0, 0), (8000, 14000)),
    retry(11972, RANDOM, (2000, 2000), (10000, 10000)),
    retry(14516, RANDOM, (5000, 5000), (6000, 6000)),
];
const MOIRA: &[Action] = &[
    fixed(15587, Victim, 16000, 14000),
    fixed(15654, Victim, 2000, 18000),
    fixed(10934, Victim, 8000, 10000),
];
const HALYCON: &[Action] = &[
    fixed(10887, Victim, 8000, 14000),
    fixed(14099, Victim, 14000, 10000),
];
const BEAST: &[Action] = &[
    retry(15506, Caster, (0, 0), NEXT_UPDATE).flags(TRIGGERED | AURA_NOT_PRESENT),
    retry(16785, Caster, (8000, 12000), (14000, 20000)),
    retry(14100, Caster, (13000, 13000), (16000, 18000)),
    retry(16636, OTHER, (0, 0), (15000, 20000)),
    retry(16788, OTHER, (10000, 10000), (10000, 12000)),
    retry(14144, Victim, (8000, 11000), (14000, 20000)),
];

// Stratholme
const CITIZEN: &[Action] = &[fixed(16336, Victim, 20000, 20000)];
const GUARDSMAN: &[Action] = &[
    retry(6713, Victim, (6000, 6000), (15000, 15000)),
    retry(11972, Victim, (4000, 4000), (8000, 8000)),
    retry(15749, Victim, (1000, 1000), (12000, 12000)),
];
const BARTHILAS: &[Action] = &[
    fixed(16793, Victim, 16000, 15000),
    fixed(10887, Victim, 12000, 15000),
    fixed(14099, Victim, 8000, 20000),
];
const NERUBENKAN: &[Action] = &[
    retry(4962, Victim, (7000, 7000), (10000, 15000)),
    retry(6016, Victim, (15000, 15000), (15000, 20000)),
];
const RAMSTEIN: &[Action] = &[
    fixed(5568, Caster, 3000, 7000),
    retry(17307, Victim, (12000, 12000), (10000, 10000)),
];
const TIMMY: &[Action] = &[
    retry(17470, Victim, (7000, 7000), (12000, 12000)),
    retry(8599, Caster, (0, 0), NEXT_UPDATE)
        .below(10)
        .flags(TRIGGERED | AURA_NOT_PRESENT),
];

const fn malown_cast(spell: u32, period: u32, chance: u8) -> Action {
    let mut action = fixed(spell, Victim, period, period);
    action.slot.probability = chance;
    action
}

const MALOWN: &[Action] = &[
    malown_cast(7713, 19000, 65),
    malown_cast(6253, 8000, 45),
    malown_cast(8552, 20000, 3),
    malown_cast(12889, 22000, 3),
    malown_cast(17831, 25000, 5),
];

// Scholomance
const JANDICE: &[Action] = &[fixed(16098, Victim, 10000, 30000)];
const MALICIA: &[Action] = &[
    fixed(17831, Victim, 4000, 65000),
    fixed(11672, RANDOM, 8000, 24000),
    fixed(10929, Caster, 15000, 10000),
    // FlashCounter starts at zero and resets on the third attempt (5 + 5 + 30 seconds).
    fixed(10917, Caster, 22000, 40000),
    fixed(10917, Caster, 27000, 40000),
    fixed(10917, Caster, 32000, 40000),
    // Healing Touch chooses its next delay from the timer remainder, not TouchCounter.
    fixed(9889, Caster, 25000, 30000).when(Condition::HealingTouch),
];
const RAVENIAN: &[Action] = &[
    fixed(15550, Victim, 24000, 10000),
    fixed(20691, Victim, 15000, 7000),
    fixed(25174, Victim, 40000, 20000),
    fixed(10101, Victim, 32000, 12000),
];
const RAS: &[Action] = &[
    fixed(18100, Caster, 2000, 180000),
    fixed(21369, RANDOM, 8000, 8000),
    fixed(18763, Victim, 18000, 24000),
    fixed(26070, Victim, 45000, 30000),
    fixed(18099, Victim, 12000, 14000),
    fixed(8398, Victim, 24000, 15000),
];
const KRASTINOV: &[Action] = &[
    fixed(16509, Victim, 8000, 10000),
    fixed(18103, Victim, 9000, 10000),
    retry(8269, Caster, (1000, 1000), (120000, 120000)).below(26),
];
const ILLUSION: &[Action] = &[retry(15584, Victim, (2000, 8000), (5000, 15000))];

// Molten Core and Blackwing Lair
const FIRELORD: &[Action] = &[
    fixed(19396, Caster, 0, 0).flags(TRIGGERED | AURA_NOT_PRESENT),
    retry(19569, Caster, (7500, 12500), (15000, 20000)),
    retry(19393, RANDOM_PLAYER, (4000, 6000), (3000, 4000)).flags(TRIGGERED),
];
const CORE_HOUND: &[Action] = &[retry(19771, Victim, (4000, 7000), (4000, 7000))];

const TALON_CLEAVE: Action = retry(15284, Victim, (5000, 9000), (5000, 9000));
const WYRMGUARD: &[Action] = &[
    TALON_CLEAVE,
    retry(24375, Caster, (8000, 8000), (8000, 14000)),
];
const OVERSEER: &[Action] = &[
    TALON_CLEAVE,
    retry(20623, RANDOM, (8000, 8000), (10000, 10000)),
];
const SEETHER: &[Action] = &[retry(22428, Caster, (15000, 15000), (15000, 15000))];
const CAPTAIN: &[Action] = &[
    fixed(22440, Caster, 0, 0).flags(TRIGGERED),
    retry(15496, Victim, (4000, 8000), (4000, 8000)),
    retry(22440, Caster, (12000, 25000), (12000, 25000)),
    retry(25050, RANDOM, (6000, 6000), (15000, 15000)),
];

// Zul'Gurub and Duskwood
const BERSERKER: &[Action] = &[
    retry(11130, Victim, (10000, 10000), (10000, 10000)),
    retry(15588, Victim, (5000, 5000), (14000, 16000)),
    retry(16508, Victim, (15000, 15000), (25000, 30000)),
    fixed(8269, Caster, 0, 0).below(50),
];
const HAKKAR: &[Action] = &[
    retry(24687, Victim, (4000, 4000), (10000, 14000)),
    retry(24688, Victim, (7000, 7000), (8000, 8000)),
    retry(24686, Victim, (12000, 12000), (10000, 10000)),
    retry(24689, Caster, (8000, 8000), (15000, 15000)),
    retry(24690, Caster, (18000, 18000), (10000, 15000)),
];
const JINDO: &[Action] = &[retry(24262, Caster, (10000, 20000), (10000, 30000))];
const JINDO_SHADE: &[Action] = &[fixed(24458, Victim, 1000, 2000)];
const GAHZRANKA: &[Action] = &[
    retry(16099, Victim, (8000, 8000), (8000, 20000)),
    retry(22421, RANDOM, (25000, 25000), (16000, 24000)),
    retry(24326, Victim, (17000, 17000), (12000, 20000)),
];
const CORRUPTER: &[Action] = &[
    retry(25805, Caster, (6000, 18000), (20000, 30000)),
    retry(25806, RANDOM_PLAYER, (10000, 20000), (35000, 40000)),
];

// Naxxramas
// boss_thaddius.cpp: Feugen schedules both events on aggro. Only Stalagg
// schedules Magnetic Pull, so Feugen's stomp never enters its post-pull delay.
const FEUGEN: &[Action] = &[
    Action {
        reset: super::Reset::RetryAfter(100),
        ..retry(28125, Caster, (15000, 20000), (15000, 20000))
    },
    Action {
        reset: super::Reset::RetryAfter(100),
        ..fixed(28135, Caster, 6000, 6000)
    },
];
const GROBBULUS: &[Action] = &[
    Action {
        reset: super::Reset::RetryAfter(100),
        ..retry(28157, Victim, (20000, 30000), (30000, 35000))
    },
    Action {
        reset: super::Reset::RetryAfter(100),
        ..retry(26662, Caster, (720000, 720000), (0, 0))
    },
];
const GLUTH: &[Action] = &[Action {
    reset: super::Reset::RetryAfter(100),
    ..fixed(28374, Caster, 105000, 105000)
}];
const ANUB_REKHAN: &[Action] = &[retry(28785, Caster, (80000, 120000), (90000, 110000))];
const SPIRIT: &[Action] = &[retry(28599, Caster, (6000, 6000), (10000, 10000))];
const EYE_STALK: &[Action] = &[retry(29407, Victim, (0, 0), NEXT_UPDATE).within(35)];
const CRYPT_GUARD: &[Action] = &[
    retry(28747, Caster, (0, 0), (0, 0)).when(Condition::HealthAtMost(50)),
    retry(28991, Caster, (12000, 12000), (12000, 12000)),
    retry(26350, Victim, (6000, 6000), (6000, 6000)),
    retry(28969, Victim, (5000, 5000), (5000, 5000)),
];

pub(super) fn actions(entry: u32) -> Option<&'static [Action]> {
    Some(match entry {
        3974 => LOKSEY,
        3983 => VISHAS,
        4971 => SLIMS_FRIEND,
        8400 => OBSIDION,
        9028 => GRIZZLE,
        9039 => DOOMREL,
        9196 => OMOKK,
        9237 => VOONE,
        9476 => DOOMGRIP,
        9568 => WYRMTHALAK,
        9819 => VETERAN,
        _ if super::moira::handles(entry) => MOIRA,
        10220 => HALYCON,
        10384 | 10385 => CITIZEN,
        10418 => GUARDSMAN,
        10430 => BEAST,
        10435 => BARTHILAS,
        10437 => NERUBENKAN,
        10439 => RAMSTEIN,
        10503 => JANDICE,
        10505 => MALICIA,
        10507 => RAVENIAN,
        10508 => RAS,
        10808 => TIMMY,
        11143 => MALOWN,
        11261 => KRASTINOV,
        11352 => BERSERKER,
        11380 => JINDO,
        11439 => ILLUSION,
        11668 => FIRELORD,
        11671 => CORE_HOUND,
        12339 => DEMETRIA,
        12460 => WYRMGUARD,
        12461 => OVERSEER,
        12464 => SEETHER,
        12467 => CAPTAIN,
        14834 => HAKKAR,
        14986 => JINDO_SHADE,
        15114 => GAHZRANKA,
        15625 => CORRUPTER,
        15930 => FEUGEN,
        15931 => GROBBULUS,
        15932 => GLUTH,
        15956 => ANUB_REKHAN,
        16164 | 16449 => SPIRIT,
        16236 => EYE_STALK,
        16573 => CRYPT_GUARD,
        _ => return None,
    })
}

pub(super) fn corrupter<W: super::SpellListSink>(
    w: &mut W,
    caster: &super::ListCaster,
    timers: &mut super::ListTimers,
    now: u64,
) {
    use super::{cast, rolled};
    let [soul, nightmare] = [CORRUPTER[0], CORRUPTER[1]];
    if timers.ready_ms.len() != 6 {
        w.list_text(caster.guid, 11269);
        // Two cast deadlines, death poll, charmed player and threat, pending death.
        timers.ready_ms = vec![
            now + rolled(w, soul.slot.initial_ms),
            now + rolled(w, nightmare.slot.initial_ms),
            now + 1000,
            0,
            0,
            0,
        ];
    }
    timers.next_pass_ms = now;
    if now > timers.ready_ms[0] && cast(w, caster, soul, timers, now) {
        timers.ready_ms[0] = now + rolled(w, soul.slot.repeat_ms);
    }
    let player = timers.ready_ms[3];
    if player != 0 && !w.list_unit_has_aura(player, 25806) {
        let mut selected = caster.clone();
        selected.victim = player;
        w.scale_victim_threat(&selected, -100);
        w.restore_threat(caster.guid, player, timers.ready_ms[4] as i64);
        timers.ready_ms[3..5].fill(0);
    }
    if now > timers.ready_ms[1] {
        // SelectAttackingTarget rolls before IsPlayer. A pet consumes this update.
        let mut targets = w.list_threat(caster.guid, &nightmare.slot);
        targets.retain(|u| !u.dead);
        if let Some(target) = super::super::pick(w, &targets)
            .filter(|guid| targets.iter().any(|u| u.guid == *guid && u.is_character))
        {
            let mut selected = caster.clone();
            selected.victim = target;
            timers.ready_ms[3] = target;
            timers.ready_ms[4] = w.victim_threat(&selected) as u64;
            let mut action = nightmare;
            action.slot.target = Victim;
            if cast(w, &selected, action, timers, now) {
                timers.ready_ms[1] = now + rolled(w, nightmare.slot.repeat_ms);
            }
        }
    }
    if now > timers.ready_ms[2] {
        timers.ready_ms[2] = now + 1000;
        let dead = std::mem::take(&mut timers.ready_ms[5]);
        if dead != 0 {
            // FillPlayerList has no break in its inner loop. The first player
            // occupies all forty slots, each with its own emote and cast.
            for _ in 0..40 {
                if !w.swallow_soul(caster.guid, dead) {
                    break;
                }
                cast(
                    w,
                    caster,
                    fixed(21307, Caster, 0, 0).flags(TRIGGERED),
                    timers,
                    now,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Named, Reset};
    use super::*;

    fn rotation(entry: u32) -> &'static [Action] {
        Named::for_entry(entry, 100, 100, || 4.0).unwrap().actions
    }

    #[test]
    fn eastern_scripts_keep_their_cast_order_and_entry_variants() {
        let cases: &[(u32, &[u32])] = &[
            (3974, &[17164, 6742]),
            (3983, &[0, 0, 2767]),
            (4971, &[7992, 15582]),
            (8400, &[12734, 10101]),
            (9028, &[6524, 8269]),
            (9039, &[15245, 12742, 12493, 13787, 15092]),
            (9196, &[24375, 18368, 18106, 24317, 20686, 22356]),
            (9237, &[15618, 15284, 10966, 15708, 15615, 16075]),
            (9476, &[15504, 11971]),
            (9568, &[11130, 23511, 20691, 20686]),
            (9819, &[15749, 11972, 14516]),
            (10076, &[15587, 15654, 10934]),
            (10220, &[10887, 14099]),
            (10418, &[6713, 11972, 15749]),
            (10430, &[15506, 16785, 14100, 16636, 16788, 14144]),
            (10435, &[16793, 10887, 14099]),
            (10437, &[4962, 6016]),
            (10439, &[5568, 17307]),
            (10503, &[16098]),
            (10505, &[17831, 11672, 10929, 10917, 10917, 10917, 9889]),
            (10507, &[15550, 20691, 25174, 10101]),
            (10508, &[18100, 21369, 18763, 26070, 18099, 8398]),
            (10808, &[17470, 8599]),
            (11143, &[7713, 6253, 8552, 12889, 17831]),
            (11261, &[16509, 18103, 8269]),
            (11439, &[15584]),
            (11668, &[19396, 19569, 19393]),
            (11671, &[19771]),
            (12460, &[15284, 24375]),
            (12461, &[15284, 20623]),
            (12464, &[22428]),
            (12467, &[22440, 15496, 22440, 25050]),
            (14986, &[24458]),
            (15114, &[16099, 22421, 24326]),
            (15625, &[25805, 25806]),
            (15931, &[28157, 26662]),
            (15932, &[28374]),
            (15956, &[28785]),
            (16164, &[28599]),
            (16168, &[28995, 29325]),
            (16236, &[29407]),
            (16446, &[28995, 29325]),
            (16449, &[28599]),
            (16573, &[28747, 28991, 26350, 28969]),
        ];
        for &(entry, spells) in cases {
            let ids: Vec<_> = rotation(entry).iter().map(|a| a.slot.spell_id).collect();
            assert_eq!(ids, spells, "entry {entry}");
        }
    }

    #[test]
    fn eastern_cooldowns_distinguish_attempts_from_successful_casts() {
        let decimate = rotation(15932)[0];
        assert_eq!(decimate.reset, Reset::RetryAfter(100));
        assert_eq!(decimate.slot.target, Caster);
        assert_eq!(decimate.slot.initial_ms, (105000, 105000));
        assert_eq!(decimate.slot.repeat_ms, decimate.slot.initial_ms);
        let swarm = rotation(15956)[0];
        assert_eq!(swarm.reset, Reset::OnSuccess);
        assert_eq!(swarm.slot.target, Caster);
        assert_eq!(swarm.slot.initial_ms, (80000, 120000));
        assert_eq!(swarm.slot.repeat_ms, (90000, 110000));
        let pain = rotation(3983)[2];
        assert_eq!(pain.reset, Reset::OnAttempt);
        assert_eq!(pain.slot.initial_ms, (5000, 5000));
        assert_eq!(pain.slot.repeat_ms, (5000, 15000));
        for (action, chance) in rotation(11143).iter().zip([65, 45, 3, 3, 5]) {
            assert_eq!(action.slot.probability, chance);
            assert_eq!(action.slot.initial_ms, action.slot.repeat_ms);
            assert_eq!(action.reset, Reset::OnAttempt);
        }
        for (heal, delay) in rotation(10505)[3..6].iter().zip([22000, 27000, 32000]) {
            assert_eq!(heal.slot.initial_ms, (delay, delay));
            assert_eq!(heal.slot.repeat_ms, (40000, 40000));
            assert_eq!(heal.reset, Reset::OnAttempt);
        }
        let knockout = rotation(10439)[1];
        assert_eq!(knockout.reset, Reset::OnSuccess);
        assert_eq!(knockout.slot.repeat_ms, (10000, 10000));
        assert_eq!(rotation(9028)[1].below_pct, Some(51));
        assert_eq!(rotation(11261)[2].below_pct, Some(26));
        let enrage = rotation(10808)[1];
        assert_eq!(enrage.below_pct, Some(10));
        assert_eq!(enrage.slot.cast_flags, TRIGGERED | AURA_NOT_PRESENT);
        assert_ne!(enrage.slot.repeat_ms, (0, 0));
    }

    #[test]
    fn eastern_one_shots_distinguish_attempts_from_successful_casts() {
        for (action, threshold, reset) in [(rotation(16573)[0], None, Reset::OnSuccess)] {
            assert_eq!(action.slot.target, Caster);
            assert_eq!(action.below_pct, threshold);
            assert_eq!(action.reset, reset);
            assert_eq!(action.slot.repeat_ms, (0, 0));
        }
        let summon = rotation(9039)[4];
        assert_eq!(summon.slot.cast_flags, TRIGGERED);
        assert_eq!(summon.reset, Reset::OnAttempt);
        assert_eq!(summon.slot.repeat_ms, (0, 0));
        let axe = rotation(9237)[5];
        assert_eq!(axe.slot.initial_ms, (1000, 1000));
        assert_eq!(axe.slot.repeat_ms, (8000, 8000));
        assert_eq!(axe.reset, Reset::OnAttempt);
    }

    #[test]
    fn eastern_target_filters_separate_the_victim_from_other_attackers() {
        assert_eq!(rotation(9039)[1].slot.target, RANDOM);
        assert_eq!(rotation(15625)[1].slot.target, RANDOM_PLAYER);
        assert_eq!(rotation(9476)[0].slot.target, Victim);
        assert_eq!(
            rotation(10430)[4].slot.target,
            RandomThreatNotTop { select_flags: 0 }
        );
        assert_eq!(
            rotation(11668)[2].slot.target,
            RandomThreat {
                select_flags: PLAYER
            }
        );
        assert_eq!(rotation(12460)[1].slot.target, Caster);
        assert_eq!(rotation(12461)[1].slot.target, RANDOM);
        let stalk = Named::for_entry(16236, 100, 100, || 35.0).unwrap();
        assert_eq!(stalk.victim_distance.to_bits(), 35.0_f32.to_bits());
        assert_eq!(stalk.actions[0].within_yd, Some(35));
    }
}
