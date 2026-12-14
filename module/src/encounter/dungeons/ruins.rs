//! vMaNGOS d9173eca, instance_ruins_of_ahnqiraj.cpp::SetData.
use super::{get_encounter_state, ENCOUNTER_DONE, KURINNAXX};
use crate::creatures::{
    eventai::RelayFlagOperation::{self, Add, Remove},
    presentation::{apply_relay_npc_flags, apply_relay_unit_flags},
    set_creature_gossip_menu,
    tick::game_creature_corpse_timer,
};
use crate::encounter::{EncounterBinding, EncounterSignal};
use crate::{game_creature_spawn, game_world_entity, time};
use lyracore_shared::constants::{npc_flags::VENDOR, unit_flags::IMMUNE_TO_NPC};
use spacetimedb::{log, ReducerContext, TimeDuration};

const MAP: u32 = 509;
const ANDOROV: u32 = 15471;
const ELITE: u32 = 15473;

/// instance_ruins_of_ahnqiraj::Update loads the disabled formation once,
/// then starts Andorov's non-repeating approach to the staging area.
pub(super) fn load_squad(ctx: &ReducerContext, instance: u64) {
    use crate::creatures::eventai::{movement, MovementOperation, StartWaypoints};
    let source = lyracore_package_delta::packed_creature_spawn_guid(ANDOROV, 301311);
    let Some(leader) = ctx
        .db
        .game_creature_spawn()
        .by_source_guid()
        .filter(source)
        .find(|spawn| spawn.map_id == MAP && spawn.instance_id == instance)
    else {
        return;
    };
    if crate::encounter::conditions::data(ctx, MAP, instance, 2) == Some(3)
        || ctx
            .db
            .game_world_entity()
            .guid()
            .find(leader.guid)
            .is_some()
    {
        return;
    }
    if let Err(err) = crate::creatures::tick::load_creature(ctx, MAP, instance, source, true) {
        log::warn!("Andorov squad load: {err}");
        return;
    }
    if let Err(err) = set_creature_gossip_menu(ctx, leader.guid, 7048) {
        log::warn!("Andorov gossip: {err}");
    }
    movement::apply(
        ctx,
        leader.guid,
        crate::creatures::current_definition_revision(ctx, leader.guid),
        MovementOperation::StartWaypoints(StartWaypoints {
            origin: 0,
            entry: 0,
            guid: 0,
            point: 0,
            delay_ms: 0,
            repeat: false,
        }),
    );
}

#[derive(Debug, Default, PartialEq)]
struct Changes {
    menu: Option<u32>,
    vendor: Option<RelayFlagOperation>,
    immunity: Option<RelayFlagOperation>,
    respawn_secs: Option<i64>,
}

fn changes(
    binding: EncounterBinding,
    signal: EncounterSignal,
    entry: u32,
    alive: bool,
    kurinnaxx_done: bool,
) -> Changes {
    use EncounterBinding::{RuinsOfAhnQirajAndorov as Andorov, RuinsOfAhnQirajRajaxx as Rajaxx};
    use EncounterSignal::{Begin, Complete, Fail, Reset};

    let mut result = Changes::default();
    match (binding, signal) {
        (Andorov, Reset | Fail) if entry == ANDOROV => result.menu = Some(6629),
        (Andorov | Rajaxx, Begin) => {
            result.immunity = Some(Remove);
            if entry == ANDOROV {
                result.menu = Some(7048);
                result.vendor = Some(Remove);
            }
        }
        (Rajaxx, Reset) if kurinnaxx_done && !alive => result.respawn_secs = Some(15 * 60),
        (Rajaxx, Complete) => {
            result.immunity = Some(Add);
            if entry == ANDOROV {
                result.menu = Some(7047);
                result.vendor = Some(Add);
                result.respawn_secs = Some(4 * 24 * 60 * 60);
            }
        }
        _ => {}
    }
    // Presentation overrides belong to a living creature's current life.
    if !alive {
        return Changes {
            respawn_secs: result.respawn_secs,
            ..Changes::default()
        };
    }
    result
}

fn offers_supplies(signal: EncounterSignal, patch: u32) -> bool {
    signal != EncounterSignal::Complete || patch >= 8
}

#[test]
fn andorov_offers_supplies_after_victory_from_patch_one_ten() {
    assert!(!offers_supplies(EncounterSignal::Complete, 7));
    assert!(offers_supplies(EncounterSignal::Complete, 8));
    assert!(offers_supplies(EncounterSignal::Begin, 7));
}

pub(crate) fn notify(
    ctx: &ReducerContext,
    instance: u64,
    binding: EncounterBinding,
    signal: EncounterSignal,
) {
    if binding == EncounterBinding::RuinsOfAhnQirajRajaxx {
        crate::creatures::ruins::cancel_wave_reset(ctx, instance);
    }
    let kurinnaxx_done = signal == EncounterSignal::Reset
        && get_encounter_state(ctx, instance, KURINNAXX) == ENCOUNTER_DONE;
    let spawns = ctx.db.game_creature_spawn();
    for entry in [ANDOROV, ELITE] {
        for mut spawn in spawns.by_entry_map().filter((entry, MAP)) {
            if spawn.instance_id != instance {
                continue;
            }
            let guid = spawn.guid;
            let unit = ctx.db.game_world_entity().guid().find(guid);
            if unit.as_ref().is_some_and(|u| {
                u.is_player() || u.entry != entry || u.map_id != MAP || u.instance_id != instance
            }) {
                continue;
            }
            let alive = unit.as_ref().is_some_and(|u| !u.dead);
            let change = changes(binding, signal, entry, alive, kurinnaxx_done);
            if let Some(op) = change.immunity {
                if let Err(err) = apply_relay_unit_flags(ctx, guid, IMMUNE_TO_NPC, op) {
                    log::warn!("Andorov squad immunity: {err}");
                }
            }
            if let Some(op) = change.vendor.filter(|_| {
                offers_supplies(
                    signal,
                    crate::realm_chat::level_setting(ctx, "WowPatch", 10),
                )
            }) {
                if let Err(err) = apply_relay_npc_flags(ctx, guid, VENDOR, op) {
                    log::warn!("Andorov vendor: {err}");
                }
            }
            if let Some(menu) = change.menu {
                if let Err(err) = set_creature_gossip_menu(ctx, guid, menu) {
                    log::warn!("Andorov gossip: {err}");
                }
            }
            let Some(seconds) = change.respawn_secs else {
                continue;
            };
            let now = time::now(ctx);
            let deadline = now
                .checked_add(TimeDuration::from_micros(seconds * 1_000_000))
                .unwrap_or(now);
            // Decay transfers this life's deadline to the spawn. Never change the
            // imported delay range or arm the spawn index while a corpse owns it.
            let timers = ctx.db.game_creature_corpse_timer();
            if let Some(mut timer) = timers.creature_guid().find(guid) {
                timer.respawn_at = deadline;
                spawn.despawn_at = timer.decay_at.min(deadline);
                timers.creature_guid().update(timer);
            } else if unit.is_none() && time::is_never(ctx, spawn.respawn_at) {
                continue;
            } else {
                spawn.respawn_at = deadline;
            }
            spawns.guid().update(spawn);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use EncounterBinding::{RuinsOfAhnQirajAndorov as Andorov, RuinsOfAhnQirajRajaxx as Rajaxx};
    use EncounterSignal::{Begin, Complete, Fail, Reset};

    #[test]
    fn andorov_opens_combat_for_the_squad_and_resets_only_his_menu() {
        assert_eq!(
            changes(Andorov, Begin, ANDOROV, true, true),
            Changes {
                menu: Some(7048),
                vendor: Some(Remove),
                immunity: Some(Remove),
                respawn_secs: None,
            }
        );
        assert_eq!(
            changes(Andorov, Begin, ELITE, true, true),
            Changes {
                immunity: Some(Remove),
                ..Changes::default()
            }
        );
        for signal in [Fail, Reset] {
            assert_eq!(
                changes(Andorov, signal, ANDOROV, true, true),
                Changes {
                    menu: Some(6629),
                    ..Changes::default()
                }
            );
            assert_eq!(
                changes(Andorov, signal, ELITE, true, true),
                Changes::default()
            );
        }
    }

    #[test]
    fn wave_seven_completion_does_not_grant_rajaxx_victory_effects() {
        for entry in [ANDOROV, ELITE] {
            assert_eq!(
                changes(Andorov, Complete, entry, true, true),
                Changes::default()
            );
        }
    }

    #[test]
    fn rajaxx_reset_requires_kurinnaxx_and_only_reschedules_dead_allies() {
        assert_eq!(
            super::super::death_event(15348, || true),
            Some((509, KURINNAXX))
        );
        for entry in [ANDOROV, ELITE] {
            assert_eq!(
                changes(Rajaxx, Reset, entry, false, true).respawn_secs,
                Some(900)
            );
            assert_eq!(
                changes(Rajaxx, Reset, entry, true, true),
                Changes::default()
            );
            assert_eq!(
                changes(Rajaxx, Reset, entry, false, false),
                Changes::default()
            );
            assert_eq!(
                changes(Rajaxx, Fail, entry, false, true),
                Changes::default()
            );
        }
    }

    #[test]
    fn rajaxx_victory_protects_both_but_only_andorov_sells_supplies() {
        assert_eq!(
            changes(Rajaxx, Complete, ANDOROV, true, true),
            Changes {
                menu: Some(7047),
                vendor: Some(Add),
                immunity: Some(Add),
                respawn_secs: Some(345600),
            }
        );
        assert_eq!(
            changes(Rajaxx, Complete, ANDOROV, false, true),
            Changes {
                respawn_secs: Some(345600),
                ..Changes::default()
            }
        );
        assert_eq!(
            changes(Rajaxx, Complete, ELITE, true, true),
            Changes {
                immunity: Some(Add),
                ..Changes::default()
            }
        );
    }
}
