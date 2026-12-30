//! duskwood.cpp — npc_watcher_blombergAI. The two reinforcements are existing
//! Darkshire residents, so Blomberg must remember whom to send back.
use super::{after, eventai, mobility, movement, ScriptedMove};
use crate::{
    creatures::{
        current_life_seq, leg,
        presentation::{self, NpcFlagsProjection},
    },
    encounter::dungeons::dialogue,
    game_melee_attack, game_world_entity, time, world, WorldEntity,
};
use eventai::{CreaturePresentationInstruction, RelayFlagOperation};
use lyracore_shared::constants::unit_flags::IMMUNE_TO_NPC;
use spacetimedb::{reducer, table, ReducerContext, ScheduleAt, Table};

pub(super) const ENTRY: u32 = 1000;
const DODDS: u32 = 888;
const PAIGE: u32 = 499;
const COMBAT_FACTION: u32 = 56;

#[table(
    accessor = game_blomberg_call,
    name = "volatile_game_blomberg_call",
    scheduled(call_watchers),
)]
pub struct BlombergCall {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    #[unique]
    pub blomberg: u64,
    pub life: u64,
}
crate::outside_table_catalog!(game_blomberg_call);

#[table(accessor = game_blomberg_watch, name = "volatile_game_blomberg_watch")]
pub struct BlombergWatch {
    #[primary_key]
    pub blomberg: u64,
    pub dodds: Option<u64>,
    pub paige: Option<u64>,
}
crate::outside_table_catalog!(game_blomberg_watch);

pub(super) fn summoned(ctx: &ReducerContext, blomberg: u64, life: u64) {
    ctx.db.game_blomberg_call().insert(BlombergCall {
        scheduled_id: 0,
        scheduled_at: after(ctx, 3001), // m_uiSayTimer < uiDiff
        blomberg,
        life,
    });
}

#[reducer]
pub fn call_watchers(ctx: &ReducerContext, row: BlombergCall) {
    if !time::scheduler_authorized(ctx)
        || !ctx
            .db
            .game_blomberg_call()
            .scheduled_id()
            .delete(row.scheduled_id)
        || mobility::summon_life_seq(ctx, row.blomberg) != row.life
    {
        return;
    }
    let Some(actor) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(row.blomberg)
        .filter(|u| u.entry == ENTRY && !u.dead)
    else {
        return;
    };
    dialogue::say_by_guid(ctx, actor.guid, 16);
    ctx.db.game_blomberg_watch().insert(BlombergWatch {
        blomberg: actor.guid,
        dodds: mobilize(ctx, &actor, DODDS, (-10_903.044, -377.539_12, 40.065_773)),
        paige: mobilize(ctx, &actor, PAIGE, (-10_906.222, -375.957_2, 39.960_278)),
    });
}

fn nearest(candidates: impl Iterator<Item = (u64, f32)>) -> Option<u64> {
    candidates
        .filter(|&(_, yards)| yards < 200.0)
        .min_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)))
        .map(|(guid, _)| guid)
}

fn mobilize(
    ctx: &ReducerContext,
    actor: &WorldEntity,
    entry: u32,
    to: (f32, f32, f32),
) -> Option<u64> {
    let at = world::position(ctx, actor);
    let radius = crate::combat::reach::bounding_radius(ctx, actor);
    let guid = nearest(
        ctx.db
            .game_world_entity()
            .by_entry()
            .filter(entry)
            .filter(|u| {
                !u.dead && crate::helpers::in_same_partition(u, actor.map_id, actor.instance_id)
            })
            .map(|u| {
                let yards = at.dist_sq(&world::position(ctx, &u)).sqrt()
                    - radius
                    - crate::combat::reach::bounding_radius(ctx, &u);
                (u.guid, yards)
            }),
    )?;
    if entry == DODDS {
        set_duty(ctx, guid, true);
    }
    let walk = ScriptedMove {
        to,
        run: false,
        travel_ms: 0,
        pathfinding: true,
        inform_point: None,
    };
    if let Err(error) = walk.start_facing(ctx, guid, Some(1.19)) {
        spacetimedb::log::warn!("Watcher {entry} could not reach his post: {error}");
    }
    Some(guid)
}

fn duty_flags(mobilized: bool) -> (NpcFlagsProjection, RelayFlagOperation) {
    if mobilized {
        (NpcFlagsProjection::Clear, RelayFlagOperation::Remove)
    } else {
        (NpcFlagsProjection::Base, RelayFlagOperation::Add)
    }
}

fn set_duty(ctx: &ReducerContext, guid: u64, mobilized: bool) {
    let (flags, immunity) = duty_flags(mobilized);
    presentation::apply_eventai_instruction(
        ctx,
        guid,
        current_life_seq(ctx, guid),
        eventai::current_definition_revision(ctx, guid).value,
        CreaturePresentationInstruction::SetNpcFlags { flags },
    );
    if mobilized {
        // TEMPFACTION_ALL is 0x05 (respawn and home), excluding combat stop.
        let _ = presentation::apply_relay_faction(ctx, guid, COMBAT_FACTION, false);
    } else {
        presentation::restore_faction(ctx, guid);
    }
    let _ = presentation::apply_relay_unit_flags(ctx, guid, IMMUNE_TO_NPC, immunity);
}

// A victim can keep Dodds in combat past Blomberg's removal. Home movement
// clears only his temporary faction in that case.
fn on_combat_duty(unit: &WorldEntity) -> bool {
    unit.entry == DODDS && unit.faction_template == COMBAT_FACTION && unit.npc_flags == 0
}

pub(crate) fn reached_home(ctx: &ReducerContext, guid: u64) {
    if ctx
        .db
        .game_world_entity()
        .guid()
        .find(guid)
        .as_ref()
        .is_some_and(on_combat_duty)
    {
        presentation::restore_faction(ctx, guid);
    }
}

pub(crate) fn removed(ctx: &ReducerContext, blomberg: u64) {
    ctx.db.game_blomberg_call().blomberg().delete(blomberg);
    let watch = ctx.db.game_blomberg_watch();
    let Some(row) = watch.blomberg().find(blomberg) else {
        return;
    };
    watch.blomberg().delete(blomberg);
    for (entry, guid) in [(DODDS, row.dodds), (PAIGE, row.paige)] {
        let Some(guid) = guid else { continue };
        let Some(mut unit) = ctx
            .db
            .game_world_entity()
            .guid()
            .find(guid)
            .filter(|u| !u.dead && u.entry == entry)
        else {
            continue;
        };
        if ctx
            .db
            .game_melee_attack()
            .attacker_guid()
            .find(guid)
            .is_some()
        {
            continue;
        }
        if !movement::returning_home(ctx, guid) {
            leg::stop(ctx, &mut unit);
            unit.leg_ends_ms = 0;
            unit.update(ctx);
            eventai::edges::await_arrival(ctx, guid, None);
        }
        if entry == DODDS {
            set_duty(ctx, guid, false);
        }
    }
}

#[test]
fn blomberg_chooses_the_nearest_watcher_strictly_inside_200_yards() {
    assert_eq!(nearest([(1, 200.0), (2, 201.0)].into_iter()), None);
    assert_eq!(
        nearest([(1, 199.9), (2, 13.0), (3, 20.0)].into_iter()),
        Some(2)
    );
}

#[test]
fn only_mobilized_dodds_loses_his_combat_faction_on_return_home() {
    let mut unit = WorldEntity::blank(5937, 0, 0, [0.0; 4]);
    unit.entry = DODDS;
    unit.faction_template = 53;
    unit.npc_flags = 2;
    assert!(!on_combat_duty(&unit));
    unit.faction_template = COMBAT_FACTION;
    unit.npc_flags = 0;
    assert!(on_combat_duty(&unit));
    unit.entry = PAIGE;
    assert!(!on_combat_duty(&unit));
}

#[test]
fn dodds_stops_offering_quests_and_loses_npc_immunity_only_on_duty() {
    assert_eq!(
        duty_flags(true),
        (NpcFlagsProjection::Clear, RelayFlagOperation::Remove)
    );
    assert_eq!(
        duty_flags(false),
        (NpcFlagsProjection::Base, RelayFlagOperation::Add)
    );
}
