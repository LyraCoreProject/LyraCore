//! ScriptedAI combat casts reuse the engagement's slot timers and spell gates.
//! UpdateAI runs on each creature update, without the Spell List's 1200 ms head start.
mod alterac;
pub(in crate::creatures) mod angerforge;
pub(crate) mod aq_trash;
pub(in crate::creatures::cycle) mod arena;
mod blackrock_spire;
mod depths;
mod dire_maul;
mod eastern;
mod emberstrife;
mod fairbanks;
pub(in crate::creatures) mod gargoyle;
mod gordok_brute;
mod kalimdor;
pub(in crate::creatures) mod lorik;
mod moira;
mod molten_core;
mod nightmare;
mod noxxion;
mod phalanx;
mod rotations;
mod stratholme;
mod thermaplugg;
mod u2_d;
mod uldaman;

use super::{
    attempt, rolled, Attempt, ListCaster, ListSlot, ListTimers, SpellListSink, INTERRUPTING,
};
use lyracore_shared::creature_spell_list::{cast_flag, SlotTarget};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Reset {
    OnAttempt,
    WithTarget,
    OnSuccess,
    RetryAfter(u64),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Condition {
    Always,
    InitiallyDormant,
    HealthBelow(u32),
    HealthAtMost(u32),
    PauseOutsideRange,
    HealingTouch,
    Melee,
    ReplaceAtHealthOrTimeout {
        pct: u32,
        slot: usize,
        text: u32,
    },
    /// A one-shot DoScriptText once health is at most `pct`; Reset rearms it.
    SayAtHealth {
        pct: u32,
        text: u32,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Action {
    condition: Condition,
    slot: ListSlot,
    reset: Reset,
    below_pct: Option<u32>,
    within_yd: Option<u8>,
}

const fn retry(
    spell_id: u32,
    target: SlotTarget,
    initial_ms: (u32, u32),
    repeat_ms: (u32, u32),
) -> Action {
    Action {
        condition: Condition::Always,
        slot: ListSlot {
            spell_id,
            script_id: 0,
            target,
            initial_ms,
            repeat_ms,
            cast_flags: 0,
            probability: 100,
            range_index: 0,
        },
        reset: Reset::OnSuccess,
        below_pct: None,
        within_yd: None,
    }
}

const fn fixed(spell_id: u32, target: SlotTarget, first: u32, repeat: u32) -> Action {
    let mut action = retry(spell_id, target, (first, first), (repeat, repeat));
    action.reset = Reset::OnAttempt;
    action
}

impl Action {
    const fn when(mut self, condition: Condition) -> Self {
        self.condition = condition;
        self
    }

    const fn flags(mut self, flags: u16) -> Self {
        self.slot.cast_flags = flags;
        self
    }

    const fn below(mut self, pct: u32) -> Self {
        self.below_pct = Some(pct);
        self
    }

    const fn within(mut self, yards: u8) -> Self {
        self.within_yd = Some(yards);
        self
    }

    const fn shield(mut self) -> Self {
        self.reset = Reset::OnAttempt;
        self.flags(cast_flag::AURA_NOT_PRESENT)
    }

    const fn require_target(mut self) -> Self {
        self.reset = Reset::WithTarget;
        self
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Named {
    pub(super) entry: u32,
    actions: &'static [Action],
    health: u32,
    max_health: u32,
    victim_distance: f32,
    pub(crate) mana: u32,
    pub(crate) max_mana: u32,
    pub(crate) stunned: bool,
}

fn cast<W: SpellListSink>(
    w: &mut W,
    caster: &ListCaster,
    action: Action,
    timers: &mut ListTimers,
    now: u64,
) -> bool {
    let slot = &action.slot;
    if caster.fleeing
        || (slot.cast_flags & INTERRUPTING == 0 && w.list_caster_is_casting(caster.guid))
    {
        return false;
    }
    let Attempt::Started { busy_ms } = attempt(w, caster, slot, timers, now) else {
        return false;
    };
    if busy_ms != 0 {
        timers.cast_spell_id = slot.spell_id;
        timers.cast_ends_ms = now + u64::from(busy_ms);
    }
    true
}

impl Named {
    pub(super) fn plugger(self) -> bool {
        self.entry == 9499
    }

    pub(crate) fn for_entry(
        entry: u32,
        health: u32,
        max_health: u32,
        distance: impl FnOnce() -> f32,
    ) -> Option<Self> {
        let actions = rotations::actions(entry)
            .or_else(|| arena::actions(entry))
            .or_else(|| depths::actions(entry))
            .or_else(|| dire_maul::actions(entry))
            .or_else(|| eastern::actions(entry))
            .or_else(|| gargoyle::actions(entry))
            .or_else(|| kalimdor::actions(entry))
            .or_else(|| alterac::actions(entry))
            .or_else(|| molten_core::actions(entry))
            .or_else(|| nightmare::actions(entry))
            .or_else(|| (entry == phalanx::ENTRY).then_some(phalanx::ACTIONS))
            .or_else(|| (entry == angerforge::ENTRY).then_some(angerforge::ACTIONS))
            .or_else(|| (entry == 7800).then_some(thermaplugg::ACTIONS))
            .or_else(|| (entry == 13282).then_some(noxxion::ACTIONS))
            .or_else(|| (entry == gordok_brute::ENTRY).then_some(gordok_brute::ACTIONS))
            .or_else(|| (entry == lorik::ENTRY).then_some(lorik::ACTIONS))
            .or_else(|| (entry == fairbanks::ENTRY).then_some(fairbanks::ACTIONS))
            .or_else(|| (entry == 11492).then_some(u2_d::ALZZIN))
            .or_else(|| uldaman::actions(entry))?;
        let victim_distance = if actions.iter().any(|a| a.within_yd.is_some()) {
            distance()
        } else {
            0.0
        };
        Some(Self {
            entry,
            actions,
            health,
            max_health,
            victim_distance,
            mana: 0,
            max_mana: 0,
            stunned: false,
        })
    }

    pub(super) fn update<W: SpellListSink>(self, w: &mut W, caster: &ListCaster, now: u64) {
        let mut timers = caster
            .timers
            .clone()
            .unwrap_or_else(|| super::armed(w, &[], now));
        if matches!(self.entry, 14720 | 14862) {
            self.update_silithus(w, caster, &mut timers, now);
        } else if self.entry == 11492 {
            if !u2_d::update(self, w, caster, &mut timers, now) {
                return;
            }
        } else if self.entry == 10503 {
            self.update_jandice(w, caster, &mut timers, now);
        } else if self.entry == 13282 {
            noxxion::update(w, caster, &mut timers, now);
        } else if self.entry == angerforge::ENTRY {
            angerforge::update(self, w, caster, &mut timers, now);
        } else if self.entry == lorik::ENTRY {
            lorik::update(self, w, caster, &mut timers, now);
        } else if self.entry == fairbanks::ENTRY {
            fairbanks::update(self, w, caster, &mut timers, now);
        } else if self.entry == 7800 {
            thermaplugg::update(self, w, caster, &mut timers, now);
        } else if matches!(self.entry, 15324 | 15335) {
            aq_trash::update(self, w, caster, &mut timers, now);
        } else if self.entry == crate::creatures::ahnqiraj::MOAM {
            self.update_moam(w, caster, &mut timers, now);
        } else if matches!(self.entry, 4490 | 10323 | 10418) {
            // The Crimson Guardsman flees once below 15 percent, as Murkdeep does.
            self.update_murkdeep(w, caster, &mut timers, now);
        } else if matches!(self.entry, 15516 | 15984) {
            self.update_whirlwind(w, caster, &mut timers, now);
        } else if self.entry == gordok_brute::ENTRY {
            gordok_brute::update(self, w, caster, &mut timers, now);
        } else if moira::handles(self.entry) {
            moira::update(self, w, caster, &mut timers, now);
        } else if self.entry == emberstrife::ENTRY {
            emberstrife::update(self, w, caster, &mut timers, now);
        } else if stratholme::handles(self.entry) {
            stratholme::update(self, w, caster, &mut timers, now);
        } else if alterac::commander(self.entry) {
            alterac::update_commander(self, w, caster, &mut timers, now);
        } else if matches!(self.entry, 9568 | 9819 | 10430) {
            blackrock_spire::update(self, w, caster, &mut timers, now);
        } else if dire_maul::actions(self.entry).is_some() {
            if !dire_maul::update(self, w, caster, &mut timers, now) {
                return;
            }
        } else if gargoyle::actions(self.entry).is_some() {
            if w.evade_outside_plague_wing(caster.guid) {
                return;
            }
            gargoyle::update(self, w, caster, &mut timers, now);
        } else if self.entry == 15625 {
            eastern::corrupter(w, caster, &mut timers, now);
        } else if nightmare::actions(self.entry).is_some() {
            nightmare::update(self, w, caster, &mut timers, now);
        } else if molten_core::actions(self.entry).is_some() {
            molten_core::update(self, w, caster, &mut timers, now);
        } else {
            self.update_actions(w, caster, &mut timers, now);
        }
        if caster.timers.as_ref() != Some(&timers) {
            w.store_list_timers(caster, timers);
        }
    }

    fn update_jandice<W: SpellListSink>(
        self,
        w: &mut W,
        caster: &ListCaster,
        timers: &mut ListTimers,
        now: u64,
    ) {
        let curse = self.actions[0];
        if timers.ready_ms.len() != 2 {
            timers.ready_ms = vec![now + u64::from(curse.slot.initial_ms.0), now + 15000];
        }
        if now > timers.ready_ms[0] {
            cast(w, caster, curse, timers, now);
            timers.ready_ms[0] = now + u64::from(curse.slot.repeat_ms.0);
        }
        if now > timers.ready_ms[1] {
            let pause = crate::encounter::dungeons::scholomance::HIDDEN_MS;
            timers.ready_ms[0] += pause;
            timers.ready_ms[1] = now + pause + 25000;
            timers.next_pass_ms = now + pause;
            timers.cast_spell_id = 0;
            timers.cast_ends_ms = 0;
            w.interrupt_list_caster(caster.guid);
            w.scale_victim_threat(caster, -99);
            w.jandice_split(caster.guid, caster.victim);
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "Keep named rotation actions together with their reset rules"
    )]
    fn update_actions<W: SpellListSink>(
        self,
        w: &mut W,
        caster: &ListCaster,
        timers: &mut super::ListTimers,
        now: u64,
    ) {
        if timers.ready_ms.len() != self.actions.len() {
            timers.ready_ms = self
                .actions
                .iter()
                .map(|a| match a.condition {
                    Condition::InitiallyDormant => u64::MAX,
                    _ if self.entry == 7228 && a.slot.spell_id == 8374 => {
                        now + u64::from(w.arcing_remaining(caster.guid))
                    }
                    _ if self.entry == 11489 && a.slot.spell_id == 22994 => 0,
                    _ => now + rolled(w, a.slot.initial_ms),
                })
                .collect();
        }
        // Paused countdowns move their deadlines forward by the elapsed update.
        let previous = timers.next_pass_ms;
        let elapsed = now.saturating_sub(previous);
        timers.next_pass_ms = now;
        if matches!(self.entry, 11489 | 15613 | 15615 | 15620)
            && w.list_caster_is_casting(caster.guid)
        {
            for due in &mut timers.ready_ms {
                *due = due.saturating_add(elapsed);
            }
            return;
        }
        if self.entry == 11489 {
            self.update_tendris(w, caster, timers, now);
            return;
        }
        for (index, action) in self.actions.iter().enumerate() {
            if self.entry == 9237
                && action.slot.spell_id == 16075
                && w.list_unit_has_aura(caster.guid, 16076)
            {
                timers.ready_ms[index] = timers.ready_ms[index].saturating_add(elapsed);
                continue;
            }
            let ready = timers.ready_ms[index];
            let in_melee = || {
                // Probe only reach. The actual attempt still checks the original slot.
                let probe = ListSlot {
                    cast_flags: cast_flag::ONLY_IN_MELEE | cast_flag::FORCE_CAST,
                    ..action.slot
                };
                w.list_slot_allows(caster, &probe, caster.victim)
            };
            let outside = action
                .within_yd
                .is_some_and(|yd| self.victim_distance >= f32::from(yd));
            match action.condition {
                Condition::ReplaceAtHealthOrTimeout { pct, slot, text }
                    if timers.ready_ms[slot] != u64::MAX =>
                {
                    // The transition runs after the old spell on this update. Its replacement
                    // starts on the next update and stays active even after healing.
                    if now >= ready
                        || crate::creatures::ai::hp_pct_below(self.health, self.max_health, pct)
                    {
                        w.list_text(caster.guid, text);
                        timers.ready_ms[slot] = u64::MAX;
                        timers.ready_ms[index] = now;
                    }
                    continue;
                }
                Condition::SayAtHealth { pct, text } => {
                    if ready != u64::MAX
                        && u64::from(self.health) * 100
                            <= u64::from(self.max_health) * u64::from(pct)
                    {
                        w.list_text(caster.guid, text);
                        timers.ready_ms[index] = u64::MAX;
                    }
                    continue;
                }
                Condition::HealthAtMost(pct)
                    if self.health == 0
                        || u64::from(self.health) * 100
                            > u64::from(self.max_health) * u64::from(pct) =>
                {
                    continue
                }
                Condition::HealthBelow(pct)
                    if !crate::creatures::ai::hp_pct_below(self.health, self.max_health, pct) =>
                {
                    continue
                }
                Condition::Melee if !in_melee() => {
                    timers.ready_ms[index] = ready.saturating_add(elapsed);
                    continue;
                }
                Condition::PauseOutsideRange if outside => {
                    timers.ready_ms[index] = ready.saturating_add(elapsed);
                    continue;
                }
                _ => {}
            }
            if action.below_pct.is_some_and(|pct| {
                !crate::creatures::ai::hp_pct_below(self.health, self.max_health, pct)
            }) {
                timers.ready_ms[index] = ready.saturating_add(elapsed);
                continue;
            }
            // Scripts using timer < diff leave zero for the next update on equality.
            let strict = match self.entry {
                13236 | 13284 => matches!(action.slot.spell_id, 15786 | 12550),
                9019 | 15956 | 16049 | 16051 | 16053 | 16055 | 16058 | 16059 => true,
                phalanx::ENTRY | 9018 | 9499 | 9938 => {
                    phalanx::strict(action, caster.timers.is_none())
                }
                4863 | 8400 | 8983 | 11439 | 12225 | 16441 => true,
                // Arcing_Timer < diff. Its initial value is undefined in the source.
                7228 => action.slot.spell_id == 8374 && caster.timers.is_some(),
                // Dispel starts ready. Shadowform and Psychic Scream have no countdown.
                12339 => {
                    action.slot.initial_ms.0 != 0
                        || (action.slot.spell_id == 17201 && caster.timers.is_some())
                }
                _ => action.condition == Condition::HealingTouch,
            };
            if now < ready || outside || (strict && now == ready) {
                continue;
            }
            if u2_d::already_active(w, caster, self.entry, action.slot.spell_id) {
                continue;
            }
            // HandleBugSpell applies an aura directly, even during another cast.
            if matches!(
                (self.entry, action.slot.spell_id),
                (15275, 802) | (15276, 804)
            ) {
                if now > ready && w.handle_twins_bug(caster.guid, action.slot.spell_id) {
                    timers.ready_ms[index] = now + rolled(w, action.slot.repeat_ms);
                }
                continue;
            }
            let mut slot = action.slot;
            let result = if caster.fleeing
                || (slot.cast_flags & INTERRUPTING == 0 && w.list_caster_is_casting(caster.guid))
            {
                Attempt::Refused
            } else {
                match attempt(w, caster, &slot, timers, now) {
                    Attempt::NoTarget if self.entry == 12339 && slot.spell_id == 17201 => {
                        slot.spell_id = 19476;
                        slot.target = SlotTarget::Victim;
                        attempt(w, caster, &slot, timers, now)
                    }
                    result => result,
                }
            };
            match result {
                Attempt::Started { busy_ms } => {
                    if busy_ms != 0 {
                        timers.cast_spell_id = slot.spell_id;
                        timers.cast_ends_ms = now + u64::from(busy_ms);
                    }
                    self.cast_started(w, caster.guid, slot.spell_id);
                }
                Attempt::NoTarget if action.reset == Reset::WithTarget => continue,
                _ if action.reset == Reset::OnSuccess => continue,
                _ => {
                    if let Reset::RetryAfter(delay) = action.reset {
                        timers.ready_ms[index] = now + delay;
                        continue;
                    }
                }
            }
            match (self.entry, slot.spell_id) {
                // Ironaya and Jadespine switch even if the attempted cast was refused.
                (7228, 10101) | (4863, 3636) => {
                    w.scale_victim_threat(caster, -100);
                    if let Some(other) = w
                        .list_threat(caster.guid, &slot)
                        .into_iter()
                        .find(|u| u.guid != caster.victim && !u.dead && u.attackable)
                    {
                        w.list_attack_start(caster.guid, other.guid);
                    }
                }
                // Krastinov resets Backhand on attempt and Frenzy only on success.
                (11261, 18103) => w.scale_victim_threat(caster, -100),
                // Ramstein's Knockout drops the victim's threat only when it starts.
                (10439, 17307) => w.scale_victim_threat(caster, -100),
                // Grizzle emotes only after a successful Frenzy, like Krastinov.
                (11261 | 9028, 8269) | (12464, 22428) => w.list_text(caster.guid, 7797),
                _ => {}
            }
            timers.ready_ms[index] = if action.condition == Condition::HealingTouch
                && ready.saturating_sub(previous) < 2
            {
                now + 5500
            } else if self.entry == 9499 {
                now + depths::plugger_repeat(w, &slot)
            } else if slot.repeat_ms == (0, 0) {
                u64::MAX
            } else {
                now + rolled(w, slot.repeat_ms)
            };
        }
        if !matches!(self.entry, 15613 | 15615 | 15620)
            && !self.actions.iter().any(|action| {
                action.below_pct.is_some()
                    || matches!(
                        action.condition,
                        Condition::Melee
                            | Condition::HealingTouch
                            | Condition::PauseOutsideRange
                            | Condition::ReplaceAtHealthOrTimeout { .. }
                            | Condition::SayAtHealth { .. }
                    )
            })
        {
            timers.next_pass_ms = timers.ready_ms.iter().copied().min().unwrap_or(now);
        }
    }
}
