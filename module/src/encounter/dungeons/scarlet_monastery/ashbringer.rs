//! at_cathedral_entrance and the independent, once-per-instance spell-hit sequence.
use super::*;
use crate::creatures::{
    eventai::{mobility::SummonDespawn, relay::RelayEquipment},
    leg, place_temporary_summon, presentation, SummonLocation,
};
use crate::spell::{CastRequest, CreatureSpellCasterAdmission};
use spacetimedb::{reducer, table, ScheduleAt, SpacetimeType, TimeDuration};

pub(super) const CATHEDRAL: u32 = key(MAP, 2);
const SCENE: u32 = key(MAP, 3);
const HIGHLORD: u32 = 16062;
pub(crate) const REACTORS: &[u32] = &[
    MOGRAINE, 4294, 4295, 4298, 4299, 4300, 4301, 4302, 4303, 4540, 4542,
];

fn starts_cathedral(has_ashbringer: bool, current: u8) -> bool {
    has_ashbringer && current == ENCOUNTER_NOT_STARTED
}

pub(crate) fn enter(ctx: &ReducerContext, player: &WorldEntity) -> bool {
    let instance = player.instance_id;
    if player.map_id != MAP
        || instance == 0
        || !crate::instance::run_is_live(ctx, instance, MAP)
        || !starts_cathedral(
            crate::spell::has_aura(ctx, player.guid, 28282),
            get_encounter_state(ctx, instance, CATHEDRAL),
        )
    {
        return false;
    }
    upsert_state_row(ctx, instance, CATHEDRAL, ENCOUNTER_IN_PROGRESS, 1);
    set_object(ctx, player, 104591, true);
    if let Some(unit) = living(ctx, player, WHITEMANE).filter(|u| !u.in_combat()) {
        let _ = crate::creatures::eventai::mobility::force_despawn(ctx, unit.guid, 0);
    }
    for &entry in REACTORS {
        for unit in ctx.db.game_world_entity().by_entry().filter(entry) {
            if unit.map_id == MAP
                && unit.instance_id == instance
                && !unit.is_player()
                && !unit.dead
                && !unit.in_combat()
            {
                let _ = presentation::apply_relay_faction(ctx, unit.guid, 35, false);
            }
        }
    }
    if let Some(commander) = living(ctx, player, MOGRAINE) {
        dialogue::say_to(ctx, commander, 12389, player.guid);
    }
    true
}

#[derive(SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub enum AshbringerAction {
    Kneel,
    Address,
    Summon,
    Arrive,
    Stand,
    Father,
    Betrayal,
    Question,
    Point,
    Roar,
    Plead,
    Forgive,
    Forgiven,
    Leave,
}

impl AshbringerAction {
    fn next(self) -> Option<(Self, i64)> {
        use AshbringerAction::*;
        Some(match self {
            Kneel => (Address, 2000),
            Summon => (Arrive, 48500),
            Arrive => (Stand, 4000),
            Stand => (Father, 2000),
            Father => (Betrayal, 4000),
            Betrayal => (Question, 4000),
            Question => (Point, 4000),
            Point => (Roar, 3000),
            Roar => (Plead, 4000),
            Plead => (Forgive, 4000),
            Forgive => (Forgiven, 4000),
            Forgiven => (Leave, 4000),
            Address | Leave => return None,
        })
    }
}

#[table(
    accessor = game_ashbringer_timer,
    name = "volatile_game_ashbringer_timer",
    scheduled(advance_ashbringer),
    index(accessor = by_instance, btree(columns = [instance])),
)]
pub struct AshbringerTimer {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    pub instance: u64,
    pub wielder: u64,
    pub highlord: u64,
    pub action: AshbringerAction,
}
crate::outside_table_catalog!(game_ashbringer_timer);

pub(crate) fn clear(ctx: &ReducerContext, instance: u64) {
    ctx.db
        .game_ashbringer_timer()
        .by_instance()
        .delete(instance);
}

fn schedule(
    ctx: &ReducerContext,
    instance: u64,
    wielder: u64,
    highlord: u64,
    action: AshbringerAction,
    ms: i64,
) {
    let now = crate::time::now(ctx);
    let due = now
        .checked_add(TimeDuration::from_micros(ms * 1000))
        .unwrap_or(now);
    ctx.db.game_ashbringer_timer().insert(AshbringerTimer {
        scheduled_id: 0,
        scheduled_at: crate::time::schedule_time(ctx, due),
        instance,
        wielder,
        highlord,
        action,
    });
}

pub(crate) fn hit(ctx: &ReducerContext, receiver: &WorldEntity, caster: u64) {
    let instance = receiver.instance_id;
    if receiver.entry != MOGRAINE
        || receiver.dead
        || receiver.map_id != MAP
        || instance == 0
        || !crate::instance::run_is_live(ctx, instance, MAP)
        || get_encounter_state(ctx, instance, SCENE) != ENCOUNTER_NOT_STARTED
        || !local_player(ctx, instance, caster)
    {
        return;
    }
    upsert_state_row(ctx, instance, SCENE, ENCOUNTER_IN_PROGRESS, 0);
    let _ = eventai::movement::apply_relay_facing(ctx, receiver.guid, Some(caster));
    schedule(
        ctx,
        instance,
        caster,
        0,
        AshbringerAction::Kneel,
        ctx.rng().gen_range(1000..=2000),
    );
    schedule(ctx, instance, caster, 0, AshbringerAction::Summon, 20);
}

fn local_player(ctx: &ReducerContext, instance: u64, guid: u64) -> bool {
    ctx.db
        .game_world_entity()
        .guid()
        .find(guid)
        .is_some_and(|u| u.is_player() && u.map_id == MAP && u.instance_id == instance)
}

fn cast(ctx: &ReducerContext, actor: &WorldEntity, spell: u32, target: u64) {
    let request = CastRequest::new(actor.guid, spell, actor.level as u8, target);
    let _ = crate::spell::begin_cast(ctx, &request, CreatureSpellCasterAdmission::Living);
}

fn summon(ctx: &ReducerContext, commander: &WorldEntity) -> Result<u64, String> {
    let guid = place_temporary_summon(
        ctx,
        commander,
        HIGHLORD,
        SummonLocation {
            x: 1_034.925_2,
            y: 1_399.065_3,
            z: 27.393204,
            orientation: 6.257957,
            lifetime_ms: 400000,
            despawn: SummonDespawn::Timed,
        },
    )?;
    let mut actor = ctx
        .db
        .game_world_entity()
        .guid()
        .find(guid)
        .ok_or("missing Highlord")?;
    actor.faction_template = 35;
    actor.display_id = 16180;
    actor.scale_x = 2.0;
    let actor = actor.update(ctx);
    presentation::apply_equipment(
        ctx,
        &actor,
        RelayEquipment {
            reset_default: false,
            main_hand: 0,
            off_hand: -1,
            ranged: -1,
        },
    )?;
    cast(ctx, &actor, 28688, guid);
    ScriptedMove {
        to: (1_150.391_1, 1398.723, 32.54613),
        run: false,
        travel_ms: 0,
        pathfinding: true,
        inform_point: None,
    }
    .start(ctx, guid)?;
    Ok(guid)
}

#[reducer]
pub fn advance_ashbringer(ctx: &ReducerContext, timer: AshbringerTimer) {
    use AshbringerAction::*;
    if !crate::time::scheduler_authorized(ctx) {
        return;
    }
    ctx.db
        .game_ashbringer_timer()
        .scheduled_id()
        .delete(timer.scheduled_id);
    let instance = timer.instance;
    if !crate::instance::run_is_live(ctx, instance, MAP) {
        return;
    }
    let Some(mut commander) = member(ctx, instance, MOGRAINE) else {
        return;
    };
    let mut guid = timer.highlord;
    let highlord = || {
        ctx.db
            .game_world_entity()
            .guid()
            .find(timer.highlord)
            .filter(|u| u.entry == HIGHLORD && u.map_id == MAP && u.instance_id == instance)
    };
    match timer.action {
        Kneel | Stand => {
            let kneel = timer.action == Kneel;
            commander.unit_bytes_1 = (commander.unit_bytes_1 & !0xff) | if kneel { 8 } else { 0 };
            commander.unit_bytes_2 = lyracore_shared::constants::sheath_state::packed_with(
                commander.unit_bytes_2,
                u8::from(!kneel),
            );
            if !kneel {
                commander.emote_state = 26;
                if let Some(actor) = highlord() {
                    let at = crate::world::position(ctx, &actor);
                    leg::stop_facing(ctx, &mut commander, (at.x, at.y));
                }
            }
            commander.update(ctx);
        }
        Address => {
            if local_player(ctx, instance, timer.wielder) {
                dialogue::say_to(ctx, commander, 12390, timer.wielder);
            }
        }
        Summon => match summon(ctx, &commander) {
            Ok(actor) => guid = actor,
            Err(error) => {
                spacetimedb::log::warn!("Ashbringer summon: {error}");
                return;
            }
        },
        Father => dialogue::say(ctx, commander, 12470),
        Plead => dialogue::say(ctx, commander, 12472),
        action => {
            let Some(mut actor) = highlord() else { return };
            match action {
                Arrive => {
                    let at = crate::world::position(ctx, &commander);
                    leg::stop_facing(ctx, &mut actor, (at.x, at.y));
                    dialogue::say(ctx, actor.update(ctx), 12469);
                }
                Betrayal => dialogue::say(ctx, actor, 12471),
                Question | Point | Roar => {
                    let emote = match action {
                        Question => 6,
                        Point => 25,
                        _ => 53,
                    };
                    let _ = crate::creatures::rest::play_emote(ctx, actor, emote, 0);
                }
                Forgive => cast(ctx, &actor, 28697, commander.guid),
                Forgiven => dialogue::say(ctx, actor, 12473),
                Leave => crate::creatures::despawn_creature_entity(ctx, guid),
                _ => unreachable!(),
            }
        }
    }
    if let Some((action, delay)) = timer.action.next() {
        schedule(ctx, instance, timer.wielder, guid, action, delay);
    }
}

#[test]
fn the_cathedral_only_opens_once_for_an_ashbringer_wielder() {
    assert!(!starts_cathedral(false, ENCOUNTER_NOT_STARTED));
    assert!(starts_cathedral(true, ENCOUNTER_NOT_STARTED));
    assert!(!starts_cathedral(true, ENCOUNTER_IN_PROGRESS));
    assert!(!starts_cathedral(true, ENCOUNTER_DONE));
    assert!(REACTORS.contains(&MOGRAINE));
    assert!(!REACTORS.contains(&WHITEMANE));
}

#[test]
fn kneeling_and_the_highlords_walk_have_independent_deadlines() {
    use AshbringerAction::*;
    assert_eq!(Kneel.next(), Some((Address, 2000)));
    assert_eq!(Address.next(), None);
    let mut at = 20;
    let mut action = Summon;
    while let Some((next, delay)) = action.next() {
        at += delay;
        if next == Arrive {
            assert_eq!(at, 48520);
        }
        action = next;
    }
    assert_eq!((action, at), (Leave, 85520));
}
