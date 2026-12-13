//! Named GameObject AI runs independently of activation, summon and respawn deadlines.
use super::*;

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObjectAction {
    Delete,
    Despawn,
    Firecracker,
    Lightning(u32),
    FirstAlarm,
    SecondAlarm,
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
        "go_bay_of_storms" => (Lightning(0), 1_000_001),
        "go_lunar_festival_firecracker" if matches!(entry, 180763 | 180764) => {
            (Firecracker, u64::from(30 + draw() % 31) * 1_000_000)
        }
        _ => return None,
    })
}

pub(super) fn shown(ctx: &ReducerContext, object: &GameObject, respawning: bool) {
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
    if respawning && name != "go_bay_of_storms" {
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
        let action = timer.action;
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
    use super::{initial, lightning_after, ObjectAction::*};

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
