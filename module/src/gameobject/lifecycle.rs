//! Named GameObject AI runs independently of activation, summon and respawn deadlines.
use super::*;
pub(crate) mod dusty_rug;
mod fireworks;
mod rifts;

#[derive(spacetimedb::SpacetimeType, Clone, Debug, PartialEq, Eq)]
pub struct BellStrike {
    pub sound: u32,
    pub left: u8,
}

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
    BellCheck,
    BellRing(BellStrike),
    AlteracFlyer(u32),
    Foulweald(Vec<u64>),
    FoulwealdWait,
    FoulwealdEnd,
    ScarabGong(u8),
    Dreadsteed(dreadsteed::Ritual),
    RitualAura(u64),
    Suppression,
    Rift(rifts::Rift),
    Fireworks(fireworks::Show),
    Urok(urok::Challenge),
    Finale(dreadsteed::Finale),
    Darrowshire(darrowshire::Battle),
    Pawn(pawn::PawnScene),
    GatherFarmers,
    KneelFarmer(Vec<u64>),
    KegSmoke(Vec<u64>),
    RugCooldown,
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
        "go_suppression" => {
            let ms = draw() % 5001;
            if ms == 0 {
                return None;
            }
            (Suppression, u64::from(ms) * 1000)
        }
        "go_bells" => (BellCheck, 0),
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

fn beacon_timer(entry: u32) -> Option<(ObjectAction, u64)> {
    let (_, flyer) = lyracore_shared::battleground::alterac_beacon(entry)?;
    // UpdateAI checks timer < diff.
    Some((ObjectAction::AlteracFlyer(flyer), 60_000_001))
}

pub(super) fn shown(ctx: &ReducerContext, object: &GameObject, respawning: bool) {
    crate::quest::replacements::returned(ctx, object);
    if object.template_entry == urok::BANNER && (object.map_id != 229 || object.instance_id == 0) {
        return urok::start(ctx, object);
    }
    if object.template_entry == darrowshire::BUNDLE {
        darrowshire::start(ctx, object);
        return;
    }
    if let Some((action, delay)) = beacon_timer(object.template_entry) {
        schedule(ctx, object.guid, action, delay);
        return;
    }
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
    if name == "go_suppression" && (object.map_id != 469 || object.instance_id == 0) {
        return;
    }
    if name == "go_cheer_speaker" {
        fireworks::Show::default().pulse(ctx, object, now_micros(ctx));
        return;
    }
    if let Some(event) = rifts::element(name) {
        let state = rifts::Rift {
            event,
            since: crate::time::now_secs(ctx) as u32,
            invaders: Vec::new(),
        };
        schedule(ctx, object.guid, ObjectAction::Rift(state), 500_001);
        return;
    }
    // Ordinary timed respawn keeps the same AI. Constructor events have already fired.
    if respawning
        && !matches!(
            name,
            "go_bay_of_storms" | "go_darkmoon_faire_music" | "go_bells" | "go_suppression"
        )
    {
        return;
    }
    if let Some((action, delay)) = initial(name, object.template_entry, || ctx.random()) {
        schedule(ctx, object.guid, action, delay);
    }
}

pub(super) fn cancel(ctx: &ReducerContext, guid: u64) {
    let timers = ctx.db.game_gameobject_ai_timer();
    if let Some(timer) = timers.go_guid().find(guid) {
        timers.go_guid().delete(guid);
        match timer.action {
            ObjectAction::Darrowshire(battle) => {
                if let Some(go) = ctx.db.game_gameobject().guid().find(guid) {
                    battle.cleanup(ctx, &go);
                }
            }
            ObjectAction::Pawn(scene) => scene.cleanup(ctx),
            ObjectAction::Urok(mut challenge) => challenge.clear(ctx),
            _ => {}
        }
    }
}

pub(super) fn schedule(ctx: &ReducerContext, guid: u64, action: ObjectAction, delay: u64) {
    let due_micros = now_micros(ctx).saturating_add(delay);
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

// go_ai_suppression::OnUse replaces the current fume timer. A repeated use
// during the pause cannot extend it. The first firing only rearms the trap.
fn suppression_delay(lashlayer_dead: bool, draw: impl FnOnce() -> u32) -> u64 {
    if lashlayer_dead {
        7 * 86400 * 1_000_000
    } else {
        u64::from(30 + draw() % 91) * 1_000_000
    }
}

fn suppression_state(ctx: &ReducerContext, mut object: GameObject, paused: bool) {
    let base = ctx
        .db
        .game_gameobject_template()
        .entry()
        .find(object.template_entry)
        .map_or(0, |t| t.flags);
    let flags = script::flags(ctx, object.guid, base);
    object.state = u8::from(paused);
    let object = object.update(ctx);
    script::set_flags(ctx, &object, if paused { flags | 1 } else { flags & !1 });
}

pub(super) fn suppress(ctx: &ReducerContext, object: GameObject) {
    if object.state != 0 {
        return;
    }
    let Some(state) = crate::instance::blackwing_lair::data(ctx, object.instance_id, 2) else {
        return;
    };
    cancel(ctx, object.guid);
    schedule(
        ctx,
        object.guid,
        ObjectAction::Suppression,
        suppression_delay(state == 3, || ctx.random()),
    );
    suppression_state(ctx, object, true);
}

fn pulse(ctx: &ReducerContext, object: GameObject) {
    use crate::game_spell_effect;
    schedule(ctx, object.guid, ObjectAction::Suppression, 5_000_000);
    if object.state != 0 {
        suppression_state(ctx, object, false);
        return;
    }
    crate::native::object::custom_anim(ctx, object.guid, 0);
    let Some(trap) = ctx
        .db
        .game_gameobject_trap()
        .entry()
        .find(object.template_entry)
    else {
        return;
    };
    let radius = ctx
        .db
        .game_spell_effect()
        .by_spell()
        .filter(trap.spell_id)
        .map(|effect| effect.radius_yd)
        .fold(0.0, f32::max);
    let center = crate::world::Position {
        x: object.x,
        y: object.y,
        z: object.z,
        orientation: object.orientation,
    };
    // Environmental traps have no unit owner. Cast on each nearby player or pet
    // with the device as the origin, preserving Suppression Aura's stealth check.
    let mut units = crate::helpers::area_candidates(
        ctx,
        object.map_id,
        object.instance_id,
        object.x,
        object.y,
        radius,
    );
    units.sort_unstable_by_key(|unit| unit.guid);
    for unit in units {
        if !unit.dead
            && (unit.is_player() || unit.has_character_owner())
            && center.dist_sq(&crate::world::position(ctx, &unit)) <= radius * radius
            && !crate::spell::is_stealthed(ctx, unit.guid)
        {
            casting::trap(ctx, &unit, &object, trap.spell_id);
        }
    }
}

pub(super) fn firecracker_used(ctx: &ReducerContext, guid: u64) {
    schedule(
        ctx,
        guid,
        ObjectAction::Firecracker,
        u64::from(ctx.random::<u32>() % 3) * 1_000_000,
    );
}

fn bell_sound(entry: u32, zone: u32, area: u32, [x, y, z]: [f32; 3]) -> Option<u32> {
    let lighthouse = matches!(area, 115 | 2079)
        || (area == 513 && (x + 3667.).powi(2) + (y + 4754.).powi(2) + (z - 1.8).powi(2) < 1.);
    match entry {
        175885 if matches!(zone, 85 | 1497 | 267 | 10) => Some(6595),
        175885 => Some(6675),
        176573 if lighthouse => Some(7197),
        176573 if matches!(zone, 1 | 1537) => Some(7234),
        176573 if matches!(zone, 141 | 1657 | 331) => Some(6674),
        176573 => Some(6594),
        _ => None,
    }
}

fn rings(sound: u32, hour: u64) -> u8 {
    if matches!(sound, 7234 | 7197) {
        1
    } else {
        ((hour + 11) % 12 + 1) as u8
    }
}

// Use the realm's configured UTC offset, also used to calculate honor days.
// The realm-list timezone is a client category, not an offset.
fn local_bell_hour(now: u64, offset_hours: i8) -> u64 {
    let utc = (now.saturating_add(1_000_000) / 3_600_000_000) as i64;
    (utc + i64::from(offset_hours)).rem_euclid(24) as u64
}

fn check_bell(ctx: &ReducerContext, object: &GameObject, now: u64) {
    // Event-linked bells reappear on each start. The two Arathi Basin bells can
    // already be present when event 78 starts, including an Operator start.
    if crate::game_events::running(ctx, 78) {
        let area = crate::terrain::area_at_height(ctx, object.map_id, object.x, object.y, object.z);
        let zone = area.as_deref().map_or(0, crate::terrain::zone_of);
        if let Some(sound) = bell_sound(
            object.template_entry,
            zone,
            area.map_or(0, |a| a.id),
            [object.x, object.y, object.z],
        ) {
            // EVENT_TIME after one second, then the first strike one second later.
            use crate::honor::game_honor_config;
            let config = ctx.db.game_honor_config().id().find(0).unwrap_or_default();
            let count = rings(sound, local_bell_hour(now, config.timezone_hours));
            schedule(
                ctx,
                object.guid,
                ObjectAction::BellRing(BellStrike { sound, left: count }),
                2_000_000,
            );
            return;
        }
    }
    schedule(ctx, object.guid, ObjectAction::BellCheck, 1_000_000);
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

// Indexed deadlines and movement-triggered checks run on the 100 ms clock.
// Keep full-map object AI and stationary searches on the slower world pass.
pub(crate) fn advance_deadlines(ctx: &ReducerContext) {
    let now = crate::time::now_micros(ctx);
    let due: Vec<_> = ctx
        .db
        .game_gameobject()
        .by_respawn_at()
        .filter(1..=now)
        .map(|object| object.guid)
        .collect();
    for guid in due {
        respawn_timer_elapsed(ctx, guid);
    }
    environment::check_approaches(ctx);
    casting::advance(ctx, now);

    // Timed object events (including Cannon Prep) have absolute deadlines.
    // Drain only due rows here, independently of the creature movement slice.
    let due: Vec<_> = ctx
        .db
        .game_gameobject_ai_timer()
        .by_due()
        .filter(..=now)
        .collect();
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
            ObjectAction::AlteracFlyer(entry) => {
                use crate::creatures::eventai::mobility::{place_object_summon, SummonDespawn};
                let at = crate::creatures::SummonLocation {
                    x: object.x,
                    y: object.y,
                    z: object.z + 30.0,
                    orientation: object.orientation,
                    lifetime_ms: 10_000,
                    despawn: SummonDespawn::AtDeath,
                };
                if let Err(reason) = place_object_summon(ctx, &object, entry, at) {
                    spacetimedb::log::warn!("Alterac beacon {guid} summon failed: {reason}");
                }
                let _ = despawn_from_relay(ctx, guid);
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
                    template,
                    if action == ObjectAction::Firecracker {
                        DespawnReason::Firecracker
                    } else {
                        DespawnReason::Direct
                    },
                );
            }
            ObjectAction::GatherFarmers => dusty_rug::gather(ctx, &object),
            ObjectAction::KneelFarmer(group) => dusty_rug::kneel(ctx, &object, group),
            ObjectAction::KegSmoke(group) => dusty_rug::finish(ctx, &object, group),
            ObjectAction::RugCooldown => {}
            ObjectAction::Foulweald(_) => {
                schedule(ctx, guid, ObjectAction::FoulwealdWait, 10_000_001);
            }
            ObjectAction::FoulwealdWait => foulweald::chief(ctx, &object),
            ObjectAction::FoulwealdEnd => foulweald::end(ctx, &object),
            ObjectAction::ScarabGong(stage) => scarab::advance(ctx, &object, stage),
            ObjectAction::Urok(state) => state.open(ctx, &object),
            ObjectAction::Finale(stage) => dreadsteed::finale(ctx, &object, stage),
            ObjectAction::Darrowshire(battle) => battle.advance(ctx, &object, now),
            ObjectAction::Pawn(scene) => scene.advance(ctx, &object),
            ObjectAction::Dreadsteed(ritual) => dreadsteed::advance(ctx, &object, ritual),
            ObjectAction::RitualAura(player) => dreadsteed::refresh(ctx, &object, player),
            ObjectAction::Suppression => pulse(ctx, object),
            ObjectAction::Rift(state) => state.pulse(ctx, &object, now),
            ObjectAction::Fireworks(show) => show.pulse(ctx, &object, now),
            ObjectAction::BellCheck => check_bell(ctx, &object, now),
            ObjectAction::BellRing(BellStrike { sound, left }) => {
                crate::native::object::sound(ctx, guid, sound);
                if left > 1 {
                    schedule(
                        ctx,
                        guid,
                        ObjectAction::BellRing(BellStrike {
                            sound,
                            left: left - 1,
                        }),
                        4_000_000,
                    );
                }
                // go_bells::once is reset by a new AI, never by the hour changing.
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
}

pub(crate) fn advance(ctx: &ReducerContext) -> usize {
    script::advance(ctx) + environment::advance(ctx)
}

#[cfg(test)]
mod tests {
    use super::{
        beacon_timer, bell_sound, cannon_delay, cannon_shots, faire_music, initial,
        lightning_after, rings, ObjectAction::*,
    };

    #[test]
    fn suppression_devices_pause_for_thirty_to_one_twenty_seconds_then_a_week() {
        assert_eq!(initial("go_suppression", 179784, || 0), None);
        assert_eq!(
            initial("go_suppression", 179784, || 5000),
            Some((Suppression, 5_000_000))
        );
        assert_eq!(super::suppression_delay(false, || 0), 30_000_000);
        assert_eq!(super::suppression_delay(false, || 90), 120_000_000);
        assert_eq!(
            super::suppression_delay(true, || unreachable!()),
            604_800_000_000
        );
    }

    #[test]
    fn bells_distinguish_the_two_theramore_sites_and_local_sounds() {
        assert_eq!(
            bell_sound(176573, 15, 513, [-3667.09, -4754., 1.80047]),
            Some(7197)
        );
        assert_eq!(bell_sound(176573, 15, 513, [0.; 3]), Some(6594));
        for (entry, zone, area, sound) in [
            (176573, 40, 115, 7197),
            (176573, 15, 2079, 7197),
            (176573, 1, 0, 7234),
            (176573, 331, 0, 6674),
            (175885, 85, 0, 6595),
            (175885, 14, 0, 6675),
        ] {
            assert_eq!(bell_sound(entry, zone, area, [0.; 3]), Some(sound));
        }
    }

    #[test]
    fn alterac_beacons_schedule_their_factions_flyer_just_after_sixty_seconds() {
        for (entries, faction, flyer) in [
            ([178724, 178725, 178726], 83, 13161),
            ([178545, 178547, 178549], 84, 13178),
        ] {
            for entry in entries {
                assert_eq!(
                    lyracore_shared::battleground::alterac_beacon(entry),
                    Some((faction, flyer))
                );
                assert_eq!(beacon_timer(entry), Some((AlteracFlyer(flyer), 60_000_001)));
            }
        }
        assert_eq!(
            beacon_timer(178605),
            Some((AlteracFlyer(13178), 60_000_001))
        );
        assert_eq!(beacon_timer(178546), None);
    }

    #[test]
    fn bells_read_local_time_one_second_after_the_event_starts() {
        let before = 3_599_000_000;
        assert_eq!(super::local_bell_hour(before - 1, -5), 19);
        assert_eq!(rings(6594, super::local_bell_hour(before, -5)), 8);
        assert_eq!(
            rings(6594, super::local_bell_hour(22 * 3_600_000_000, 2)),
            12
        );
        assert_eq!(super::local_bell_hour(before, 0), 1);
    }

    #[test]
    fn bells_strike_twelve_at_midnight_and_noon_but_horns_only_once() {
        assert_eq!(
            initial("go_bells", 175885, || unreachable!()),
            Some((BellCheck, 0))
        );
        for hour in [0, 12, 24] {
            assert_eq!(rings(6594, hour), 12);
            assert_eq!(rings(7234, hour), 1);
            assert_eq!(rings(7197, hour), 1);
        }
        assert_eq!(rings(6675, 23), 11);
    }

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
