//! Named GameObject AI runs independently of activation, summon and respawn deadlines.
use super::*;

#[derive(spacetimedb::SpacetimeType, Clone, Debug, PartialEq, Eq)]
pub enum ObjectAction {
    Delete,
    Despawn,
    Firecracker,
    Lightning(u32),
    FirstAlarm,
    SecondAlarm,
    FaireMusic,
    Cannon(Vec<u64>),
}

#[table(accessor = game_gameobject_ai_timer, index(accessor = by_due, btree(columns = [due_micros])))]
pub struct GameObjectAiTimer {
    #[primary_key]
    pub go_guid: u64,
    pub due_micros: u64,
    pub action: ObjectAction,
}

crate::outside_table_catalog!(game_gameobject_ai_timer);

fn initial(name: &str, entry: u32, draw: impl FnOnce() -> u32) -> Option<(ObjectAction, u64)> {
    use ObjectAction::*;
    // A strict timer < diff fires on the first tick *past* its deadline.
    Some(match name {
        "go_containment_coffer" => (Despawn, 20_000_000),
        "go_firework_rocket" => (Despawn, 0),
        "go_unforged_seal" | "go_forged_seal" => (Delete, 180_000_001),
        "go_putrid_shroom" => (Delete, 121_000_001),
        "go_darkmoon_faire_music" => (FaireMusic, 1_000_000),
        "go_bay_of_storms" => (Lightning(0), 1_000_001),
        "go_lunar_festival_firecracker" if matches!(entry, 180763 | 180764) => {
            (Firecracker, u64::from(30 + draw() % 31) * 1_000_000)
        }
        _ => return None,
    })
}

pub(super) fn shown(ctx: &ReducerContext, object: &GameObject, respawning: bool) {
    if object.template_entry == 181136 && !respawning {
        crate::creatures::eventai::scourge::circle(ctx, object, true);
        return;
    }
    let Some(settings) = ctx
        .db
        .game_gameobject_script_start()
        .entry()
        .find(object.template_entry)
    else {
        return;
    };
    let name = settings.script_name.as_str();
    // Ordinary timed respawn keeps the same AI. Constructor events have already fired.
    if respawning && !matches!(name, "go_bay_of_storms" | "go_darkmoon_faire_music") {
        return;
    }
    if let Some((action, delay)) = initial(name, object.template_entry, || ctx.random()) {
        schedule(ctx, object.guid, action, delay);
    }
}

pub(super) fn cancel(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_gameobject_ai_timer().go_guid().delete(guid);
}

pub(super) fn schedule(ctx: &ReducerContext, guid: u64, action: ObjectAction, delay: u64) {
    let due_micros = now_micros(ctx) + delay;
    let timers = ctx.db.game_gameobject_ai_timer();
    // Multiple firecracker uses can only bring the first pending despawn forward.
    if let Some(old) = timers.go_guid().find(guid) {
        if old.due_micros <= due_micros {
            return;
        }
        cancel(ctx, guid);
    }
    timers.insert(GameObjectAiTimer {
        go_guid: guid,
        due_micros,
        action,
    });
}

pub(super) fn firecracker_used(ctx: &ReducerContext, guid: u64) {
    schedule(
        ctx,
        guid,
        ObjectAction::Firecracker,
        u64::from(ctx.random::<u32>() % 3) * 1_000_000,
    );
}

fn faire_music(active: impl Fn(u32) -> bool) -> (Option<u32>, u64) {
    ((active(4) || active(5)).then_some(8440), 5_000_000)
}

fn cannon_delay(spell: u32) -> Option<u64> {
    matches!(spell, 24743 | 24832).then_some(3_600_000)
}

// Aura::HandlePeriodicTriggerSpell queues one animation per application on
// the original object. Several riders can use it before the first shot.
pub(super) fn cannon_prep(ctx: &ReducerContext, guid: u64, user: u64, spell: u32) {
    use lyracore_shared::spell::taxonomy::A_PERIODIC_SELF_TRIGGER;
    let Some(delay) = cannon_delay(spell) else {
        return;
    };
    let now = crate::time::now(ctx);
    if !crate::spell::auras_on(ctx, user).any(|a| {
        a.spell_id == spell && a.eff_kind == A_PERIODIC_SELF_TRIGGER && a.applied_at == now
    }) {
        return;
    }
    let timers = ctx.db.game_gameobject_ai_timer();
    let due_micros = now.to_micros_since_unix_epoch() as u64 + delay;
    if let Some(mut timer) = timers.go_guid().find(guid) {
        if let ObjectAction::Cannon(later) = &mut timer.action {
            later.push(due_micros);
            timers.go_guid().update(timer);
        }
    } else {
        timers.insert(GameObjectAiTimer {
            go_guid: guid,
            due_micros,
            action: ObjectAction::Cannon(Vec::new()),
        });
    }
}

fn cannon_shots(later: &[u64], now: u64) -> (usize, &[u64]) {
    let ready = later.partition_point(|&deadline| deadline <= now);
    (1 + ready, &later[ready..])
}

fn lightning_after(animation: u32, draw: u32) -> (ObjectAction, u64) {
    (
        ObjectAction::Lightning((animation + 1) % 3),
        u64::from(3000 + draw % 5001) * 1000 + 1,
    )
}

pub(crate) fn advance(ctx: &ReducerContext, now: u64) -> usize {
    let due: Vec<_> = ctx
        .db
        .game_gameobject_ai_timer()
        .by_due()
        .filter(..=now)
        .collect();
    let count = due.len();
    for timer in due {
        let guid = timer.go_guid;
        let action = timer.action.clone();
        if !ctx.db.game_gameobject_ai_timer().delete(timer) {
            continue;
        }
        let Some(object) = ctx
            .db
            .game_gameobject()
            .guid()
            .find(guid)
            .filter(|go| !go.despawned)
        else {
            continue;
        };
        match action {
            ObjectAction::FirstAlarm | ObjectAction::SecondAlarm => {
                deadmines::alarm(ctx, &object, action == ObjectAction::FirstAlarm);
            }
            ObjectAction::Delete => {
                let _ = remove_from_script(ctx, &object);
            }
            ObjectAction::Despawn | ObjectAction::Firecracker => {
                crate::native::object::despawn_anim(ctx, guid);
                let template = ctx
                    .db
                    .game_gameobject_template()
                    .entry()
                    .find(object.template_entry);
                finish_despawn(
                    ctx,
                    object,
                    0,
                    template,
                    action == ObjectAction::Firecracker,
                );
            }
            ObjectAction::FaireMusic => {
                let (music, delay) = faire_music(|id| crate::game_events::running(ctx, id));
                if let Some(track) = music {
                    crate::native::object::music(ctx, guid, track);
                }
                schedule(ctx, guid, action, delay);
            }
            ObjectAction::Cannon(later) => {
                let (shots, pending) = cannon_shots(&later, now);
                for _ in 0..shots {
                    crate::native::object::custom_anim(ctx, guid, 0);
                }
                if let Some((&due_micros, rest)) = pending.split_first() {
                    ctx.db.game_gameobject_ai_timer().insert(GameObjectAiTimer {
                        go_guid: guid,
                        due_micros,
                        action: ObjectAction::Cannon(rest.to_vec()),
                    });
                }
            }
            ObjectAction::Lightning(animation) => {
                crate::native::object::custom_anim(ctx, guid, animation);
                let (next, delay) = lightning_after(animation, ctx.random());
                schedule(ctx, guid, next, delay);
            }
        }
    }
    count
}

#[cfg(test)]
mod tests {
    use super::{
        cannon_delay, cannon_shots, faire_music, initial, lightning_after, ObjectAction::*,
    };

    #[test]
    fn faire_music_rechecks_both_open_events_even_after_a_silent_pulse() {
        assert_eq!(
            initial("go_darkmoon_faire_music", 180335, || unreachable!()),
            Some((FaireMusic, 1_000_000))
        );
        for id in [23, 24, 0, 4, 5] {
            let track = if matches!(id, 4 | 5) {
                Some(8440)
            } else {
                None
            };
            assert_eq!(faire_music(|event| event == id), (track, 5_000_000));
        }
    }

    #[test]
    fn cannon_fires_for_each_due_rider_and_keeps_later_shots() {
        assert_eq!(cannon_delay(24743), Some(3_600_000));
        assert_eq!(cannon_delay(24832), Some(3_600_000));
        assert_eq!(cannon_delay(24731), None);
        let later = [3_600_000, 4_600_000, 5_600_000];
        assert_eq!(cannon_shots(&later, 3_600_000), (2, &later[1..]));
        assert_eq!(cannon_shots(&later, 5_599_999), (3, &later[2..]));
        assert_eq!(cannon_shots(&[], 3_600_000), (1, &[][..]));
    }

    #[test]
    fn named_lifetimes_distinguish_deletion_from_despawn_and_strict_expiry() {
        for (name, action, delay) in [
            ("go_unforged_seal", Delete, 180_000_001),
            ("go_forged_seal", Delete, 180_000_001),
            ("go_putrid_shroom", Delete, 121_000_001),
            ("go_containment_coffer", Despawn, 20_000_000),
            ("go_firework_rocket", Despawn, 0),
        ] {
            assert_eq!(initial(name, 0, || unreachable!()), Some((action, delay)));
        }
        assert_eq!(initial("", 180851, || unreachable!()), None);
    }

    #[test]
    fn only_two_firecrackers_despawn_without_use() {
        let name = "go_lunar_festival_firecracker";
        for entry in [180763, 180764] {
            assert_eq!(initial(name, entry, || 0), Some((Firecracker, 30_000_000)));
            assert_eq!(initial(name, entry, || 30), Some((Firecracker, 60_000_000)));
        }
        assert_eq!(initial(name, 180765, || unreachable!()), None);
    }

    #[test]
    fn bay_of_storms_cycles_three_animations_with_millisecond_jitter() {
        assert_eq!(
            initial("go_bay_of_storms", 180670, || unreachable!()),
            Some((Lightning(0), 1_000_001))
        );
        assert_eq!(lightning_after(0, 0), (Lightning(1), 3_000_001));
        assert_eq!(lightning_after(1, 1234), (Lightning(2), 4_234_001));
        assert_eq!(lightning_after(2, 5000), (Lightning(0), 8_000_001));
    }
}
