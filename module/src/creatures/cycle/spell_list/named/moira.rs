//! vmangos boss_emperor_dagran_thaurissan.cpp boss_moira_bronzebeardAI::UpdateAI, the script of
//! Princess Moira and the High Priestess of Thaurissan.
use super::super::slot_target;
use super::{cast, fixed, Action, ListCaster, ListTimers, Named, SpellListSink};
use lyracore_shared::creature_spell_list::SlotTarget::InstanceCreature;

pub(super) fn handles(entry: u32) -> bool {
    matches!(entry, 8929 | 10076)
}

// DATA_EMPEROR: she heals Dagran while he lives below full health.
const HEAL: Action = fixed(15586, InstanceCreature(11), 12000, 10000);

pub(super) fn update<W: SpellListSink>(
    named: Named,
    w: &mut W,
    caster: &ListCaster,
    timers: &mut ListTimers,
    now: u64,
) {
    let heal = named.actions.len();
    if timers.ready_ms.len() != heal + 1 {
        timers.ready_ms = named
            .actions
            .iter()
            .chain([&HEAL])
            .map(|a| now + u64::from(a.slot.initial_ms.0))
            .collect();
    }
    for (index, action) in named.actions.iter().copied().chain([HEAL]).enumerate() {
        // UpdateAI uses timer < diff, and every timer restarts whatever the cast did.
        if now <= timers.ready_ms[index] {
            continue;
        }
        if index != heal
            || slot_target(w, caster, &action.slot).is_some_and(|emperor| w.list_unit_hurt(emperor))
        {
            cast(w, caster, action, timers, now);
        }
        timers.ready_ms[index] = now + u64::from(action.slot.repeat_ms.0);
    }
    timers.next_pass_ms = timers.ready_ms.iter().copied().min().unwrap_or(now);
}
