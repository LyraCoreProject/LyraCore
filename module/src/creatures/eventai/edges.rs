use std::collections::HashSet;

use spacetimedb::ReducerContext;
use spacetimedb::{table, Table};

use super::engine::{evaluate, EventAiWorld};
use super::mobility::game_creature_ai_summon_origin;
use super::{CreatureState, DefinitionRevision, EventAiRequest, EventContext, EventKind};
use crate::creatures::cycle::{aq_trash, formation_slot, Home, Point};
use crate::creatures::patrol;
use crate::creatures::tick::CreaturePathPoint;
use crate::creatures::{
    ame, ashenvale_escorts, barrens_escorts, daphne, darkshore_follow, demetria, erland, grark,
    ignatz, jail_break, kernobee, miran, obsidion, piznik, quest_escorts, remtravel, rinji, tapoke,
    thousand_needles, volcor,
};
use crate::creatures::{arathi_escorts, breen};
use crate::encounter::{blackrock_depths, dungeons, EncounterSignal};
use crate::{
    game_creature_ai_rule_state, game_creature_ai_state, game_creature_spawn, game_melee_attack,
    game_world_entity, WorldEntity,
};

pub(crate) fn runs_eventai(ctx: &ReducerContext, creature: &WorldEntity) -> bool {
    !creature.is_player()
        && (creature.owner_guid == 0 || crate::creatures::guardian::is_guardian(ctx, creature.guid))
}

#[table(
    accessor = game_creature_ai_reset_deferral,
    name = "volatile_game_creature_ai_reset_deferral",
)]
pub struct CreatureAiResetDeferral {
    #[primary_key]
    #[unique]
    pub creature_guid: u64,
}

#[table(
    accessor = game_creature_ai_returning_home,
    name = "volatile_game_creature_ai_returning_home",
)]
pub struct CreatureAiReturningHome {
    #[primary_key]
    #[unique]
    pub creature_guid: u64,
    /// Legacy column. Every arrival reloads the creature's addon, even an empty one.
    #[default(false)]
    pub rests: bool,
    /// PatrolMovementGenerator samples the leader once when the member evades.
    #[default(None::<CreaturePathPoint>)]
    pub formation_reset: Option<CreaturePathPoint>,
}

/// A creature that is home after an evade.
#[must_use]
pub(crate) struct HomeArrival;

pub(crate) fn begin_death_dispatch(
    ctx: &ReducerContext,
    victim_guid: u64,
    killer_guid: Option<u64>,
) {
    let deferrals = ctx.db.game_creature_ai_reset_deferral();
    for creature_guid in Some(victim_guid).into_iter().chain(killer_guid) {
        if deferrals.creature_guid().find(creature_guid).is_none() {
            deferrals.insert(CreatureAiResetDeferral { creature_guid });
        }
    }
}

pub(crate) fn finish_death_dispatch(
    ctx: &ReducerContext,
    victim_guid: u64,
    killer_guid: Option<u64>,
) {
    let deferrals = ctx.db.game_creature_ai_reset_deferral();
    // Unit::Kill notifies the summoner after JustDied. Owned pets also finish
    // dispatch here, even when they have no creature-death hook.
    if let Some(origin) = ctx
        .db
        .game_creature_ai_summon_origin()
        .creature_guid()
        .find(victim_guid)
    {
        notify_summoner(
            ctx,
            EventKind::OnSummonedDeath,
            origin.summoner_guid,
            victim_guid,
        );
    }
    deferrals.creature_guid().delete(victim_guid);
    if let Some(killer_guid) = killer_guid {
        deferrals.creature_guid().delete(killer_guid);
        if !crate::combat::is_engaged(ctx, killer_guid) {
            reset_engagement(ctx, killer_guid);
        }
    }
}

// deathknight_understudy_ai::Aggro calls immediately, independently of periodic help.
fn aggro_help_range(entry: u32) -> Option<f32> {
    const DEATHKNIGHT_UNDERSTUDY: u32 = 16803;
    (entry == DEATHKNIGHT_UNDERSTUDY).then_some(30.0)
}

#[test]
fn only_the_understudy_calls_for_help_on_aggro() {
    assert_eq!(aggro_help_range(16803), Some(30.0));
    assert_eq!(aggro_help_range(16061), None); // Instructor Razuvious
}

fn aggro_flags(ctx: &ReducerContext, unit: &WorldEntity, victim: u64) {
    use crate::game_creature_template;
    let dungeon = crate::instance::is_dungeon_map(unit.map_id);
    if !dungeon && !unit.has_character_owner() {
        return;
    }
    let Some(template) = ctx.db.game_creature_template().entry().find(unit.entry) else {
        return;
    };
    if template.combat_ping && unit.has_character_owner() {
        let at = crate::world::position(ctx, unit);
        crate::group::push_event(
            ctx,
            unit.owner_guid,
            lyracore_shared::group::event_kind::MINIMAP_PING,
            unit.guid,
            lyracore_shared::group::encode_minimap_ping(at.x, at.y),
        );
    }
    if dungeon
        && template.force_raid_combat
        && crate::pass::unit(ctx, victim)
            .is_some_and(|enemy| enemy.is_player() || enemy.has_character_owner())
    {
        super::start_zone_combat(ctx, unit.guid);
    }
}

fn encounter_combat(ctx: &ReducerContext, guid: u64, victim: Option<u64>) {
    let Some(unit) = ctx.db.game_world_entity().guid().find(guid) else {
        return;
    };
    if let Some(target) = victim {
        crate::creatures::scripted_text::aggro(ctx, &unit);
        aggro_flags(ctx, &unit, target);
    }
    match (unit.entry, victim) {
        (crate::encounter::sylvanas::ENTRY, _) => {
            crate::encounter::sylvanas::combat(ctx, guid, victim.is_some())
        }
        (412 | crate::creatures::stitches::selkin::ENTRY, _) => {
            crate::creatures::stitches::combat(ctx, guid, victim.is_some())
        }
        (crate::creatures::maws::ENTRY, Some(_)) => crate::creatures::maws::aggro(ctx, &unit),
        (crate::creatures::jail_break::REGINALD, Some(target)) => {
            crate::creatures::jail_break::aggro(ctx, &unit, target);
        }
        (grark::ENTRY, Some(_)) => grark::aggro(ctx, guid),
        (crate::creatures::argelmach::ENTRY, Some(target)) => {
            crate::creatures::argelmach::aggro(ctx, &unit, target)
        }
        (ame::ENTRY, target) => ame::combat_changed(ctx, &unit, target),
        (erland::ENTRY, Some(target)) => erland::aggro(ctx, guid, target),
        (quest_escorts::GALEN, Some(target)) => quest_escorts::aggro(ctx, guid, target),
        (remtravel::ENTRY, Some(target)) => remtravel::aggro(ctx, guid, target),
        (volcor::ENTRY, Some(_)) => volcor::aggro(ctx, guid),
        (tapoke::ENTRY, Some(target)) => tapoke::aggro(ctx, &unit, target),
        (arathi_escorts::KINELORY | arathi_escorts::PROFESSOR, Some(target)) => {
            arathi_escorts::aggro(ctx, &unit, target)
        }
        (rinji::ENTRY, Some(target)) => rinji::aggro(ctx, guid, target),
        (obsidion::OBSIDION, Some(_)) => obsidion::aggro(ctx, guid),
        (crate::creatures::solenor::ENTRY, Some(target)) => {
            crate::creatures::solenor::aggro(ctx, &unit, target);
        }
        (darkshore_follow::KINDAL, Some(target)) => {
            ignatz::say_to(ctx, guid, 4122 + ctx.random::<u32>() % 4, target);
        }
        (ignatz::ENTRY, Some(target)) => ignatz::aggro(ctx, &unit, target),
        (barrens_escorts::GILTHARES, Some(target)) => barrens_escorts::aggro(ctx, &unit, target),
        _ => {}
    }
    if let (Some(target), Some(range)) = (victim, aggro_help_range(unit.entry)) {
        crate::creatures::call_for_help(ctx, guid, target, Some(range));
    }
    if unit.entry == crate::creatures::cleaner::ENTRY && victim.is_some() {
        crate::creatures::cleaner::aggro(ctx, unit);
        return;
    }
    if victim.is_some() {
        crate::creatures::regional_ai::aggro(ctx, &unit);
    }
    if victim.is_some() && unit.map_id == 30 {
        crate::creatures::alterac_command::aggro(ctx, &unit);
        crate::creatures::alterac_troops::aggro(ctx, &unit);
        crate::creatures::u2_d::alterac_spell(ctx, &unit, true);
    }
    // The Feralas arena bosses fight outdoors, so they announce before the Instance-only calls.
    if victim.is_some() && matches!(unit.entry, 11447 | 11497 | 11498 | 14325) {
        crate::creatures::dire_maul_reactions::aggro(ctx, &unit);
    }
    if unit.instance_id == 0 {
        return;
    }
    let engaged = victim.is_some();
    if let Some(target) = victim {
        crate::creatures::cycle::gargoyle::aggro(ctx, &unit);
        aq_trash::aggro(ctx, &unit);
        crate::creatures::ahnqiraj::reset_boss_aura(ctx, &unit, Some(target));
        crate::creatures::anubisath::aggro(ctx, &unit, target);
        crate::creatures::death_talon::aggro(ctx, &unit, target);
        crate::creatures::naxx_hazards::aggro(ctx, &unit, target);
        crate::creatures::ruins::aggro(ctx, &unit);
        if unit.map_id == 409 {
            crate::instance::molten_core::ragnaros::aggro(ctx, &unit, target);
            crate::instance::molten_core::reactions::aggro(ctx, &unit);
        }
        if unit.map_id == 43 && unit.entry == 3678 {
            dungeons::wailing_caverns::escort::aggro(ctx, unit.guid, target);
        }
        if unit.map_id == 90 && unit.entry == dungeons::grubbis::EMI {
            dungeons::grubbis::aggro(ctx, guid, target);
        }
        dungeons::razorfen::aggro(ctx, &unit, target);
        crate::creatures::onyxia::aggro(ctx, &unit);
        crate::creatures::brood_afflictions::aggro(ctx, &unit);
        crate::creatures::nefarian::aggro(ctx, &unit);
        crate::creatures::doan::aggro(ctx, &unit);
        crate::creatures::willey::aggro(ctx, &unit);
        crate::creatures::maleki::aggro(ctx, &unit);
        crate::creatures::dark_touched::aggro(ctx, &unit);
        crate::creatures::wyrmthalak::aggro(ctx, &unit, target);
        crate::creatures::bat_rider::aggro(ctx, &unit);
        crate::creatures::smite::aggro(ctx, &unit);
        crate::creatures::students::aggro(ctx, &unit);
        crate::creatures::dathrohan::aggro(ctx, &unit);
        crate::creatures::stratholme_named::aggro(ctx, &unit);
        crate::creatures::doomgrip::aggro(ctx, &unit, target);
        crate::creatures::dire_maul_brute::aggro(ctx, &unit, target);
        crate::creatures::wing_buffet::aggro(ctx, &unit);
        crate::creatures::renataki::aggro(ctx, &unit);
        crate::creatures::mandokir::aggro(ctx, &unit, target);
        crate::creatures::arlokk::aggro(ctx, &unit);
        crate::creatures::venoxis::aggro(ctx, &unit);
        crate::creatures::vaelastrasz::aggro(ctx, &unit);
        crate::creatures::ouro::aggro(ctx, &unit);
        crate::creatures::vekniss::aggro(ctx, &unit);
        crate::creatures::u2_e::aggro(ctx, &unit);
        dungeons::zulfarrak::assist(ctx, &unit, target);
        crate::gameobject::named_use::arlokk_engaged(ctx, &unit);
    } else {
        crate::creatures::ahnqiraj::reset_moam(ctx, &unit);
        if unit.entry == 8516 {
            dungeons::razorfen::stop_casting(ctx, unit.guid);
        }
        crate::creatures::cycle::gargoyle::at_home(ctx, &unit, false);
        crate::gameobject::named_use::boss_reset(ctx, &unit, true);
    }
    crate::instance::blackwing_lair::combat(ctx, &unit, engaged);
    crate::creatures::blackwing::combat_changed(ctx, &unit, engaged);
    dungeons::combat(ctx, &unit, engaged);
    blackrock_depths::boss_event(
        ctx,
        &unit,
        if engaged {
            EncounterSignal::Begin
        } else {
            EncounterSignal::Fail
        },
    );
}

crate::game_hook!(on_aggro, fn creature_ai_on_aggro(ctx, payload) {
    crate::creatures::guard_posts::call(ctx, payload.creature_guid, payload.target_guid);
    super::mobility::combat_changed(ctx, payload.creature_guid);
    crate::creatures::silithus::aggro(ctx, payload.creature_guid, payload.target_guid);
    encounter_combat(ctx, payload.creature_guid, Some(payload.target_guid));
    evaluate_edge(
        ctx,
        EventKind::OnAggro,
        payload.creature_guid,
        Some(payload.target_guid),
        None,
        ctx.db
            .game_melee_attack()
            .attacker_guid()
            .find(payload.creature_guid)
            .map(|attack| attack.target_guid),
        payload.assist,
    );
    crate::creatures::spell_list::first_pass(ctx, payload.creature_guid);
});

/// Whether a script or the way home still moves the creature.
pub(in crate::creatures) fn acts(ctx: &ReducerContext, guid: u64) -> bool {
    let returning = ctx.db.game_creature_ai_returning_home();
    returning.creature_guid().find(guid).is_some() || super::relay::runs_script(ctx, guid)
}

/// vmangos wakes the cells around every active object. In the open world that kept about 5,300
/// creatures awake with nobody online, so there an active spawn wakes only itself. Two are exceptions,
/// because they move creatures that would stay behind asleep: Cork Gizelton leads a summoned caravan and Grunt Gargal sends Warlord Goretooth on his round.
pub(in crate::creatures) fn active_spawn_wakes_cells(instance_id: u64, entry: u32) -> bool {
    const GRUNT_GARGAL: u32 = 9086;
    instance_id != 0 || matches!(entry, crate::creatures::gizelton::CORK | GRUNT_GARGAL)
}

#[test]
fn active_spawns_wake_cells_in_instances_and_where_they_move_their_neighbours() {
    assert!(!active_spawn_wakes_cells(0, 721));
    assert!(active_spawn_wakes_cells(3, 721));
    assert!(active_spawn_wakes_cells(0, 11_625));
    assert!(active_spawn_wakes_cells(0, 9086));
}

crate::game_hook!(on_creature_spawn, fn creature_ai_on_creature_spawn(ctx, payload) {
    let Some(creature) = crate::pass::unit(ctx, payload.guid) else {
        return;
    };
    if creature.dead {
        // The two default corpses still initialize their Symbol of Life AI.
        crate::creatures::faulk::reset(ctx, &creature);
        return;
    }
    if !runs_eventai(ctx, &creature) {
        return;
    }
    if dungeons::zulgurub::hide_unfished(ctx, &creature) {
        return;
    }
    if dungeons::zulfarrak::duplicate_gahzrilla(ctx, &creature) {
        crate::creatures::despawn_creature_entity(ctx, creature.guid);
        return;
    }
    reset_creature_lifecycle(ctx, payload.guid);
    crate::creatures::silithus::spawn(ctx, &creature);
    crate::creatures::regional_ai::spawned(ctx, &creature);
    crate::game_events::scourge::capital_spawn(ctx, &creature);
    crate::creatures::maws::spawn(ctx, &creature);
    crate::creatures::plugger::reset(ctx, &creature);
    if creature.entry == crate::creatures::solenor::ENTRY {
        crate::creatures::solenor::reset(ctx, creature.guid);
    }
    if creature.entry == crate::creatures::cleaner::ENTRY {
        crate::creatures::cleaner::reset(ctx, &creature, false);
    }
    crate::creatures::chicken::reset(ctx, &creature);
    crate::creatures::faulk::reset(ctx, &creature);
    tapoke::friend_reset(ctx, &creature);
    crate::creatures::cycle::lorik::upkeep(ctx, &creature);
    if matches!(creature.entry, 12920 | 12939) {
        crate::creatures::triage::forget(ctx, payload.guid);
    }
    crate::creatures::doan::reset(ctx, &creature);
    crate::creatures::willey::reset(ctx, &creature);
    crate::creatures::maleki::reset(ctx, &creature);
    crate::creatures::dark_touched::reset(ctx, &creature);
    crate::creatures::wyrmthalak::reset(ctx, &creature);
    crate::creatures::death_talon::reset(ctx, &creature);
    crate::creatures::mandokir::reset(ctx, &creature);
    crate::creatures::brood_afflictions::reset_totem(ctx, &creature);
    crate::creatures::bat_rider::reset(ctx, &creature);
    crate::creatures::smite::reset(ctx, &creature);
    crate::creatures::students::reset(ctx, &creature);
    crate::creatures::dathrohan::reset(ctx, &creature);
    crate::creatures::onyxia::reset(ctx, &creature);
    if crate::creatures::ouro::reset(ctx, &creature) {
        return;
    }
    if crate::creatures::blackwing::reset(ctx, &creature) {
        return;
    }
    dungeons::created(ctx, &creature);
    blackrock_depths::seven::created(ctx, &creature);
    if creature.map_id == 329 {
        crate::instance::stratholme::residents::reset(ctx, &creature, true);
    }
    crate::creatures::cycle::gargoyle::at_home(ctx, &creature, true);
    crate::creatures::ahnqiraj::created(ctx, &creature);
    crate::creatures::twins::reset(ctx, &creature);
    crate::creatures::u2_d::alterac_spell(ctx, &creature, false);
    crate::creatures::u2_d::reset_alzzin(ctx, &creature);
    crate::creatures::vekniss::reset(ctx, &creature);
    crate::creatures::aq_actors::reset(ctx, &creature);
    crate::creatures::u2_e::spawned(ctx, &creature);
    aq_trash::reset(ctx, &creature);
    // Creature::LoadFromDB and AddToWorld set the initial state before OnSpawn scripts.
    if let Some(spawn) = ctx.db.game_creature_spawn().guid().find(payload.guid) {
        if crate::creatures::patrol_sleep::starts_awake(ctx, &spawn) {
            let mut state = super::mobility::initial_state(payload.guid, spawn.life_seq);
            state.active_object = true;
            state.wakes_cells = active_spawn_wakes_cells(creature.instance_id, creature.entry);
            state.react_state = super::mobility::initial_react_state(ctx, payload.guid);
            ctx.db.game_creature_ai_state().insert(state);
        }
    }
    if crate::creatures::alterac_troops::spawn(ctx, &creature) {
        return;
    }
    if creature.entry == crate::creatures::unbagwa::ENTRY {
        crate::creatures::unbagwa::reset(ctx, creature.guid);
    }
    if creature.entry == 268 {
        crate::creatures::stitches::reset(ctx, creature.guid);
    }
    if creature.entry == 11016 && creature.map_id == 1 {
        crate::creatures::felwood::respawn(ctx, creature.guid);
    }
    demetria::reset(ctx, &creature, true);
    match creature.entry {
        quest_escorts::THERYLUNE | quest_escorts::DALINDA => quest_escorts::spawn(ctx, creature.guid),
        crate::creatures::gizelton::CORK => crate::creatures::gizelton::spawn(ctx, creature.guid),
        ashenvale_escorts::FEERO => ashenvale_escorts::spawn(ctx, creature.guid),
        remtravel::ENTRY => remtravel::spawn(ctx, creature.guid),
        volcor::ENTRY => volcor::spawn(ctx, creature.guid),
        tapoke::ENTRY => tapoke::spawn(ctx, &creature),
        _ => {}
    }
    if creature.entry == arathi_escorts::KINELORY {
        arathi_escorts::spawn(ctx, creature.guid);
    }
    if creature.entry == rinji::ENTRY {
        rinji::spawn(ctx, creature.guid);
    }
    if creature.entry == barrens_escorts::GILTHARES {
        barrens_escorts::spawn(ctx, creature.guid);
    }
    if matches!(creature.entry,
        darkshore_follow::KERLONIAN | darkshore_follow::RINGO | darkshore_follow::KINDAL
    ) {
        darkshore_follow::spawn(ctx, creature.guid);
    }
    if creature.entry == kernobee::ENTRY {
        kernobee::spawn(ctx, creature.guid);
    }
    if creature.entry == obsidion::OBSIDION {
        obsidion::reset(ctx, creature.guid);
    }
    if creature.entry == piznik::PIZNIK {
        piznik::spawn(ctx, creature.guid);
    }
    crate::creatures::viscidus::created(ctx, &creature);
crate::creatures::naxx_hazards::created(ctx, &creature);
    super::scourge::created(ctx, &creature);
    evaluate_spawn(&mut super::engine::DatabaseWorld::new(ctx), payload.guid, || {
        edge_context(ctx, EventKind::OnSpawn, payload.guid, None, None, None, false)
    });
    crate::creatures::ruins::reset(ctx, &creature);
});

crate::game_hook!(on_creature_death, fn creature_ai_on_creature_death(ctx, payload) {
    match payload.entry {
        crate::creatures::clockwork::MORTAR | crate::creatures::clockwork::BOMB => crate::creatures::clockwork::forget(ctx, payload.creature_guid),
        crate::creatures::cleaner::ENTRY => crate::creatures::cleaner::forget(ctx, payload.creature_guid),
        14484 | 14485 => crate::creatures::havenfire::died(ctx, payload.creature_guid),
        14494 => crate::creatures::havenfire::forget(ctx, payload.creature_guid),
        13441 | 13577 => crate::creatures::alterac_troops::commander_died(ctx, payload.creature_guid),
        12920 | 12939 => crate::creatures::triage::forget(ctx, payload.creature_guid),
        jail_break::WINDSOR | jail_break::REGINALD => {
            jail_break::died(ctx, payload.entry, payload.creature_guid, payload.instance_id);
        }
        crate::creatures::gizelton::CORK => crate::creatures::gizelton::failed(ctx, payload.creature_guid),
        15381 => crate::creatures::silithus::abort(ctx, payload.creature_guid),
        14862 | 15183 => crate::creatures::silithus::forget(ctx, payload.creature_guid),
        crate::encounter::krug::ENTRY => crate::encounter::krug::forget(ctx, payload.creature_guid),
        crate::creatures::torek::ENTRY => crate::creatures::torek::died(ctx, payload.creature_guid),
        _ => {}
    }
    crate::creatures::stormwind_duels::died(ctx, payload.entry, payload.creature_guid);
    if payload.entry == crate::creatures::unbagwa::ENTRY {
        crate::creatures::unbagwa::forget(ctx, payload.creature_guid);
    }
    if payload.entry == demetria::DEMETRIA {
        demetria::forget(ctx, payload.creature_guid);
    }
    if matches!(
        payload.entry,
        ashenvale_escorts::FEERO | ashenvale_escorts::RUUL |
        quest_escorts::GALEN | quest_escorts::THERYLUNE | quest_escorts::DALINDA |
        daphne::ENTRY |
        crate::creatures::melizza::ENTRY |
        remtravel::ENTRY |
        tapoke::ENTRY |
        volcor::ENTRY |
        arathi_escorts::KINELORY | arathi_escorts::PROFESSOR | breen::ENTRY |
        ame::ENTRY | erland::ENTRY | grark::ENTRY | ignatz::ENTRY | miran::ENTRY | rinji::ENTRY | barrens_escorts::GILTHARES | barrens_escorts::SHREDDER
            | thousand_needles::LAKOTA | thousand_needles::PAOKA
    ) {
        if payload.entry == tapoke::ENTRY {tapoke::dismiss(ctx, payload.creature_guid);}
        ignatz::died(ctx, payload.creature_guid);
    }
    if matches!(payload.entry,
        darkshore_follow::KERLONIAN | darkshore_follow::THRESHWACKONATOR
        | darkshore_follow::RINGO | darkshore_follow::KINDAL
    ) {
        darkshore_follow::died(ctx, payload.creature_guid);
    }
    if payload.entry == 7997 {
        crate::creatures::darters::died(ctx, payload.creature_guid);
    }
    if payload.entry == kernobee::ENTRY {
        kernobee::died(ctx, payload.creature_guid);
    }
    if payload.entry == piznik::PIZNIK {
        piznik::died(ctx, payload.creature_guid, payload.instance_id);
    }
    crate::creatures::felwood::died(ctx, payload.entry, payload.creature_guid);
    crate::creatures::simone::died(ctx, payload.entry, payload.creature_guid);
    crate::creatures::scripted_text::died(ctx, payload);
    if payload.entry == crate::creatures::remulos::ENTRY {
        crate::creatures::remulos::died(ctx, payload.creature_guid);
    }
    if super::saurfang::infantry(payload.entry) {
        super::saurfang::infantry_died(ctx, payload.creature_guid);
    }
    crate::game_events::invader_died(ctx, payload.entry);
    super::scourge::died(ctx, payload);
    dungeons::died(ctx, payload);
    crate::instance::stratholme::residents::died(ctx, payload);
    crate::creatures::ahnqiraj::died(ctx, payload);
    aq_trash::died(ctx, payload);
    crate::creatures::anubisath::died(ctx, payload);
crate::creatures::death_talon::died(ctx,payload);
crate::creatures::naxx_hazards::died(ctx,payload);
    if matches!(payload.entry, 11497 | 11484 | 14502) {
        if let Some(unit) = ctx.db.game_world_entity().guid().find(payload.creature_guid) {
            crate::creatures::dire_maul_reactions::death(ctx, &unit);
        }
    }
    crate::creatures::twins::died(ctx, payload);
    crate::creatures::vekniss::died(ctx, payload);
    crate::creatures::aq_actors::died(ctx, payload);
    crate::creatures::u2_e::died(ctx, payload);
    crate::creatures::ruins::died(ctx, payload);
    crate::creatures::doan::died(ctx, payload);
    crate::creatures::scarlet_trainees::died(ctx, payload);
    crate::creatures::willey::died(ctx, payload);
    crate::creatures::maleki::died(ctx, payload);
    crate::creatures::dark_touched::died(ctx, payload);
    crate::creatures::wyrmthalak::died(ctx, payload);
    crate::creatures::bat_rider::died(ctx, payload);
    crate::creatures::smite::died(ctx, payload);
    crate::creatures::students::died(ctx, payload);
    crate::creatures::dathrohan::died(ctx, payload);
    crate::creatures::stratholme_named::died(ctx, payload);
    crate::creatures::wing_buffet::died(ctx, payload);
    crate::creatures::maws::died(ctx, payload);
    crate::creatures::magrami::died(ctx, payload);
    crate::creatures::regional_ai::forget(ctx, payload.creature_guid);
    crate::creatures::renataki::died(ctx, payload);
    crate::creatures::mandokir::died(ctx, payload);
    crate::creatures::brood_afflictions::totem_died(ctx, payload);
    crate::creatures::arlokk::died(ctx, payload);
    crate::creatures::venoxis::died(ctx, payload);
    crate::creatures::vaelastrasz::died(ctx, payload);
    crate::instance::molten_core::reactions::died(ctx, payload);
    if matches!(payload.entry, blackrock_depths::DOOMREL | blackrock_depths::MAGMUS | blackrock_depths::DOOMGRIP | blackrock_depths::DAGRAN) {
        if let Some(unit) = ctx.db.game_world_entity().guid().find(payload.creature_guid) {
            blackrock_depths::boss_event(ctx, &unit, EncounterSignal::Complete);
        }
    }
    evaluate_edge(
        ctx,
        EventKind::OnDeath,
        payload.creature_guid,
        (payload.killer_guid != 0).then_some(payload.killer_guid),
        None,
        (payload.current_target_guid != 0).then_some(payload.current_target_guid),
        false,
    );
    crate::creatures::didier::died(ctx, payload.creature_guid, payload.entry);
    notify_group_death(ctx, payload.creature_guid, payload.entry);
    // A corpse remains addressable until the summon is actually removed.
    super::cancel_relay_arrivals(ctx, payload.creature_guid);
    reset_creature_lifecycle(ctx, payload.creature_guid);
    crate::creatures::festival::died(ctx, payload.entry, payload.creature_guid);
});

// CreatureGroup::OnMemberDied addresses the original leader before the other members.
fn notify_group_death(ctx: &ReducerContext, victim: u64, entry: u32) {
    use crate::creatures::patrol::living_peer;

    let Some(slot) = patrol::slot(ctx, victim) else {
        return;
    };
    let Some(dead) = ctx.db.game_world_entity().guid().find(victim) else {
        return;
    };
    let (source, leader, options) = (slot.source_guid, slot.leader_guid, slot.options);
    let members = patrol::members(ctx, dead.instance_id, leader);
    let options = members
        .iter()
        .fold(options, |flags, row| flags | row.options);
    for recipient in death_recipients(
        source,
        leader,
        options,
        members.into_iter().map(|row| row.source_guid),
    ) {
        let Some(guid) = living_peer(ctx, &dead, recipient) else {
            continue;
        };
        let target = ctx
            .db
            .game_melee_attack()
            .attacker_guid()
            .find(guid)
            .map(|attack| attack.target_guid);
        let mut context = edge_context(
            ctx,
            EventKind::OnGroupMemberDied(source == leader),
            guid,
            Some(victim),
            None,
            target,
            false,
        );
        context.creature_entry = Some(entry);
        context.engaged = crate::combat::is_engaged(ctx, guid);
        super::evaluate_context(ctx, EventAiRequest::Edge(context));
    }
}

fn death_recipients(
    source: u64,
    leader: u64,
    options: u32,
    members: impl Iterator<Item = u64>,
) -> impl Iterator<Item = u64> {
    const INFORM_LEADER: u32 = 0x40;
    const INFORM_MEMBERS: u32 = 0x80;
    let original = (source != leader && options & INFORM_LEADER != 0).then_some(leader);
    original.into_iter().chain(members.filter(move |&member| {
        member != source && member != leader && options & INFORM_MEMBERS != 0
    }))
}

#[test]
fn group_death_informs_the_leader_and_surviving_peers_independently() {
    let recipients = |victim, flags| {
        let members = [2, 3].into_iter();
        death_recipients(victim, 1, flags, members).collect::<Vec<_>>()
    };
    assert!(recipients(2, 1).is_empty());
    assert_eq!(recipients(2, 0x40), [1]);
    assert_eq!(recipients(2, 0x80), [3]);
    assert_eq!(recipients(2, 0xc0), [1, 3]);
    assert_eq!(recipients(1, 0xc0), [2, 3]);
}

crate::game_hook!(on_death, fn creature_ai_on_unit_death(ctx, payload) {
    if lyracore_shared::guid::is_creature(payload.killer_guid) {
        crate::creatures::silithus::slay(ctx, payload.killer_guid);
        crate::creatures::scripted_text::slay(ctx, payload.killer_guid);
        crate::creatures::alterac_troops::slay(ctx, payload.killer_guid, payload.victim_is_player);
        dungeons::thermaplugg::slay(ctx, payload.killer_guid);
        aq_trash::slay(ctx, payload.killer_guid, payload.victim_guid);
        crate::creatures::stratholme_named::slay(ctx, payload.killer_guid);
    }
    if !payload.victim_is_player || payload.killer_guid == 0 {
        return;
    }
    let Some(killer) = ctx.db.game_world_entity().guid().find(payload.killer_guid) else {
        return;
    };
    crate::creatures::onyxia::slay(ctx, &killer);
    if killer.entry == crate::creatures::remulos::ERANIKUS {
        dungeons::dialogue::say_by_guid(ctx, killer.guid, 11027);
    }
    if killer.map_id == 533 && killer.entry == dungeons::naxxramas::gothik::ENTRY {
        dungeons::dialogue::say_by_guid(ctx, killer.guid, 13027);
    }
    if killer.map_id == 70 && killer.entry == 2748 && killer.instance_id != 0 {
        dungeons::uldaman::yell(ctx, killer.guid, 6215);
    }
    if runs_eventai(ctx, &killer) {
        let mut context = edge_context(
            ctx,
            EventKind::OnKill,
            killer.guid,
            Some(payload.victim_guid),
            None,
            Some(payload.victim_guid),
            false,
        );
        context.invoker_is_player = Some(true);
        context.engaged = true;
        super::evaluate_context(ctx, EventAiRequest::Edge(context));
    }
});

pub(super) fn notify_summoner(ctx: &ReducerContext, kind: EventKind, summoner: u64, summon: u64) {
    let entities = ctx.db.game_world_entity();
    let Some(unit) = entities.guid().find(summon) else {
        return;
    };
    if unit.entry == crate::encounter::krug::HUNTER {
        match kind {
            EventKind::OnSummonedDeath => {
                crate::encounter::krug::hunter_died(ctx, summoner, summon)
            }
            EventKind::OnSummonedDespawn => {
                crate::encounter::krug::hunter_removed(ctx, summoner, summon)
            }
            _ => {}
        }
    }
    if unit.entry == 1000 && kind == EventKind::OnSummonedDespawn {
        crate::creatures::stitches::blomberg::removed(ctx, summon);
    }
    if unit.entry == 412
        && matches!(
            kind,
            EventKind::OnSummonedDeath | EventKind::OnSummonedDespawn
        )
    {
        crate::creatures::stitches::ended(ctx, summoner, summon);
    }
    if unit.entry == 4781 && kind == EventKind::OnSummonedDespawn {
        dungeons::razorfen::gopher::forget(ctx, summon);
    }
    if kind == EventKind::OnSummonedDeath && matches!(unit.entry, 7138 | 7139) {
        crate::creatures::felwood::irontree_died(ctx, summoner, summon);
    }
    // A player or GameObject can also own a temporary summon.
    let Some(owner) = entities.guid().find(summoner) else {
        return;
    };
    if !runs_eventai(ctx, &owner)
        || (owner.map_id, owner.instance_id) != (unit.map_id, unit.instance_id)
    {
        return;
    }
    if !owner.dead
        && owner.entry == crate::creatures::gizelton::CORK
        && kind == EventKind::OnSummonedDeath
    {
        crate::creatures::gizelton::died(ctx, summoner, summon);
    }
    if !owner.dead && owner.entry == ashenvale_escorts::FEERO && kind == EventKind::OnSummonedDeath
    {
        ashenvale_escorts::summon_died(ctx, summoner, unit.entry);
    }
    if owner.entry == crate::creatures::unbagwa::ENTRY
        && matches!(
            kind,
            EventKind::OnSummonedDeath | EventKind::OnSummonedDespawn
        )
    {
        crate::creatures::unbagwa::removed(
            ctx,
            summoner,
            summon,
            kind == EventKind::OnSummonedDespawn && !unit.dead,
        );
    }
    if owner.entry == breen::ENTRY && kind == EventKind::OnSummonedDeath {
        breen::died(ctx, summoner, summon);
    }
    if owner.entry == grark::ENTRY && kind == EventKind::OnSummonedDeath {
        grark::summon_died(ctx, summoner, summon);
    }
    if kind == EventKind::OnSummonedDeath
        && owner.entry == miran::ENTRY
        && !owner.dead
        && unit.entry == miran::RAIDER
    {
        miran::raider_died(ctx, summoner);
    }
    if owner.entry == obsidion::OBSIDION
        && unit.entry == obsidion::LATHORIC
        && kind == EventKind::OnSummonedDespawn
    {
        obsidion::lathoric_left(ctx, &owner, summon);
    }
    if unit.entry == crate::creatures::viscidus::GLOB {
        crate::creatures::viscidus::glob_left(
            ctx,
            &owner,
            &unit,
            kind == EventKind::OnSummonedDeath,
        );
    }
    if kind == EventKind::OnSummonedDeath
        && unit.entry == crate::creatures::ahnqiraj::MANA_FIEND
        && unit.owner_guid == summoner
    {
        crate::creatures::ahnqiraj::fiend_died(ctx, &owner);
    }
    if kind == EventKind::OnSummonedDeath
        && owner.entry == 14890
        && !owner.dead
        && unit.entry == 15302
    {
        crate::creatures::nightmare::shade_died(ctx, owner.guid);
    }
    if kind == EventKind::OnSummonedDeath
        && owner.map_id == 533
        && owner.entry == dungeons::naxxramas::gothik::ENTRY
    {
        dungeons::naxxramas::gothik::summon_died(ctx, &owner, &unit);
    }
    if kind == EventKind::OnSummonedDeath
        && owner.map_id == 409
        && owner.entry == 12018
        && !owner.dead
        && matches!(unit.entry, 11663 | 11664)
    {
        crate::instance::molten_core::reactions::guard_died(ctx, &owner);
    }
    let mut context = edge_context(ctx, kind, summoner, Some(summon), None, None, false);
    context.creature_entry = Some(unit.entry);
    super::evaluate_context(ctx, EventAiRequest::Edge(context));
}

/// A matching rule may replace the movement. Let the next idle pass choose the next leg.
pub(crate) fn movement_inform(
    ctx: &ReducerContext,
    guid: u64,
    arrival: super::MovementInform,
) -> bool {
    let Some(creature) = ctx.db.game_world_entity().guid().find(guid) else {
        return false;
    };
    if let super::MovementInform::Waypoint(point) = arrival {
        if demetria::arrived(ctx, &creature, point) {
            return true;
        }
    }
    if let super::MovementInform::Point(point) = arrival {
        if matches!(creature.entry, 14484 | 14485) {
            crate::creatures::havenfire::arrived(ctx, &creature, point);
            return true;
        }
        if point == crate::creatures::assistance::ASSISTANCE_POINT {
            crate::creatures::assistance::arrived(ctx, creature);
            return true;
        }
        if creature.entry == crate::creatures::viscidus::GLOB && point != 0 {
            crate::creatures::viscidus::arrived(ctx, &creature);
        }
        dungeons::naxxramas::sapphiron::arrived(ctx, &creature, point);
        if creature.entry == 4781 && point == 1 {
            dungeons::razorfen::gopher::arrived(ctx, &creature);
        }
        crate::creatures::spirit_shade::arrived(ctx, &creature, point);
        crate::creatures::silithus::arrived(ctx, &creature, point);
        crate::encounter::foulweald::arrived(ctx, &creature, point);
        dungeons::thermaplugg::landed(ctx, &creature, point);
        dungeons::zulfarrak::arrived(ctx, &creature, point);
        if creature.map_id == 409 && creature.entry == 12018 {
            crate::instance::molten_core::ragnaros::summoning_arrival(ctx, &creature, point);
        }
        dungeons::zulgurub::arrived(ctx, &creature, point);
        if creature.entry == 8497 && point == 1 {
            dungeons::sunken_temple::hakkar::arrived(ctx, &creature);
        }
        dungeons::maraudon::arrived(ctx, &creature, point);
        crate::creatures::u2_e::follow::arrived(ctx, &creature, point);
        crate::creatures::u2_e::peon::arrived(ctx, &creature, point);
        crate::creatures::scarlet_trainees::arrived(ctx, &creature, point);
        crate::creatures::minion_casts::arrived(ctx, &creature, point);
        crate::creatures::maws::arrived(ctx, &creature, point);
        crate::creatures::magrami::arrived(ctx, &creature, point);
        crate::creatures::mandokir::arrived(ctx, &creature, point);
        crate::creatures::vekniss::arrived(ctx, &creature, point);
        crate::creatures::u2_d::alzzin_arrived(ctx, &creature, point);
        crate::creatures::dire_maul_reactions::advance_route(ctx, &creature, point);
        piznik::arrived(ctx, &creature, point);
        crate::creatures::redpath::arrived(ctx, &creature, point);
        breen::arrived(ctx, &creature, point);
        crate::creatures::festival::arrived(ctx, &creature, point);
        crate::gameobject::darrowshire::arrived(ctx, &creature, point);
        crate::creatures::onyxia::arrived(ctx, &creature, point);
        crate::gameobject::deadmines::overseer_arrived(ctx, &creature, point);
    }
    let kind = EventKind::OnMovementInform(arrival);
    if creature.dead
        || !runs_eventai(ctx, &creature)
        || !super::combat::definition_for(ctx, guid)
            .rules
            .iter()
            .any(|rule| rule.event.kind() == kind)
    {
        return false;
    }
    let mut context = edge_context(
        ctx,
        kind,
        guid,
        None,
        None,
        (creature.target_guid != 0).then_some(creature.target_guid),
        false,
    );
    context.engaged = crate::combat::is_engaged(ctx, guid);
    super::evaluate_context(ctx, EventAiRequest::Edge(context));
    true
}

pub(crate) fn eventai_on_spell_hit(
    ctx: &ReducerContext,
    caster_guid: u64,
    target_guid: u64,
    spell_id: u32,
    school_mask: u32,
) {
    crate::creatures::spirit_shade::hit(ctx, caster_guid, spell_id);
    crate::creatures::ouro::hit(ctx, caster_guid, target_guid, spell_id);
    if let Some(target) = ctx.db.game_world_entity().guid().find(target_guid) {
        crate::creatures::training_dummy::hit(ctx, &target, caster_guid);
        crate::creatures::minion_casts::spell_hit(ctx, &target, spell_id);
        crate::creatures::silithus::hit(ctx, caster_guid, &target, spell_id);
        crate::creatures::wing_buffet::hit(ctx, caster_guid, &target, spell_id);
        crate::encounter::foulweald::spell_hit(ctx, &target, spell_id);
        crate::creatures::students::spell_hit(ctx, &target, spell_id);
        crate::creatures::naxx_hazards::spell_hit(ctx, &target, caster_guid, spell_id);
        if target.entry == crate::creatures::solenor::ENTRY && spell_id == 14268 {
            crate::creatures::solenor::clip(ctx, &target);
        }
        darkshore_follow::spell_hit(ctx, &target, spell_id);
        crate::creatures::quest_releases::spell_hit(ctx, &target, caster_guid, spell_id);
        crate::creatures::u2_d::apply_salve(ctx, &target, caster_guid, spell_id);
        crate::creatures::plugger::spell_hit(ctx, &target, caster_guid, spell_id);
        crate::creatures::faulk::spell_hit(ctx, &target, caster_guid, spell_id);
        crate::creatures::triage::spell_hit(ctx, &target, caster_guid, spell_id);
        crate::creatures::havenfire::hit(ctx, &target, caster_guid, spell_id);
        crate::creatures::venture_co::spell_hit(ctx, &target, spell_id);
        crate::creatures::felwood::ooze_hit(ctx, &target, spell_id);
        // Owned totems also receive their named SpellHit callback.
        super::spell_hit::on_hit(ctx, &target, caster_guid, spell_id);
        if spell_id == 24811 {
            crate::creatures::nightmare::draw_spirit(ctx, caster_guid, &target);
        }
        if target.map_id == 533 && target.entry == dungeons::naxxramas::gothik::TRIGGER {
            dungeons::naxxramas::gothik::anchor_hit(ctx, &target, spell_id);
        }
        if spell_id == 28441 {
            dungeons::scarlet_monastery::ashbringer::hit(ctx, &target, caster_guid);
            crate::creatures::fairbanks::spell_hit(ctx, &target, caster_guid, spell_id);
        }
        super::scourge::hit(ctx, &target, caster_guid, spell_id);
        crate::creatures::festival::spell_hit(ctx, &target, spell_id);
        if spell_id == 17368 && target.map_id == 329 {
            crate::instance::stratholme::residents::blaster(ctx, &target, caster_guid);
        }
        crate::creatures::ahnqiraj::spell_hit(ctx, &target, spell_id);
        crate::creatures::viscidus::spell_hit(ctx, &target, school_mask);
        crate::creatures::u2_e::spell_hit(ctx, &target, caster_guid, spell_id, school_mask);
        if target.map_id == 70 && target.instance_id != 0 {
            dungeons::uldaman::spell_hit(ctx, &target, caster_guid, spell_id);
        }
        if target.map_id == 409 && target.instance_id != 0 {
            crate::instance::molten_core::reactions::spell_hit(ctx, &target, spell_id);
        }
        if runs_eventai(ctx, &target) {
            let mut context = edge_context(
                ctx,
                EventKind::OnSpellHit,
                target.guid,
                Some(caster_guid),
                None,
                (target.target_guid != 0).then_some(target.target_guid),
                false,
            );
            context.spell_id = Some(spell_id);
            context.spell_school_mask = school_mask;
            super::evaluate_context(ctx, EventAiRequest::Edge(context));
        }
    }
    if let Some(caster) = ctx.db.game_world_entity().guid().find(caster_guid) {
        if !caster.is_player() && super::spell_hit::despawn_after_hit(caster.entry, spell_id) {
            crate::creatures::despawn_creature_entity(ctx, caster_guid);
            return;
        }
        if spell_id == 16075 && caster.entry == 9237 && !caster.is_player() {
            super::spell_hit::axe_landed(ctx, &caster);
        }
        if spell_id == dungeons::zulgurub::jeklik::LIQUID_FIRE {
            dungeons::zulgurub::jeklik::impact(ctx, &caster, target_guid);
        }
        if spell_id == 28157 {
            dungeons::naxxramas::slime_spray(ctx, &caster, target_guid);
        }
        if runs_eventai(ctx, &caster) {
            let mut context = edge_context(
                ctx,
                EventKind::OnSpellHitTarget,
                caster.guid,
                (target_guid != 0).then_some(target_guid),
                None,
                (caster.target_guid != 0).then_some(caster.target_guid),
                false,
            );
            context.spell_id = Some(spell_id);
            context.spell_school_mask = school_mask;
            super::evaluate_context(ctx, EventAiRequest::Edge(context));
        }
    }
}

pub(crate) fn eventai_on_stealth_alert(
    ctx: &ReducerContext,
    creature_guid: u64,
    invoker_guid: u64,
) {
    evaluate_edge(
        ctx,
        EventKind::OnStealthAlert,
        creature_guid,
        Some(invoker_guid),
        None,
        None,
        false,
    );
}

pub(crate) fn eventai_on_script_event(
    ctx: &ReducerContext,
    creature_guid: u64,
    event: u32,
    data: u32,
) {
    send_script_event(ctx, creature_guid, event, data, None);
}

pub(super) fn send_script_event(
    ctx: &ReducerContext,
    creature_guid: u64,
    event: u32,
    data: u32,
    invoker: Option<u64>,
) {
    let Some(creature) = ctx.db.game_world_entity().guid().find(creature_guid) else {
        return;
    };
    if !runs_eventai(ctx, &creature) {
        return;
    }
    if matches!(creature.entry, jail_break::DUGHAL | jail_break::TOBIAS) {
        if let Some(player) = invoker {
            jail_break::free(ctx, &creature, player);
        }
    }
    if creature.map_id == 43 && creature.entry == 3678 {
        if let Some(player) = invoker {
            dungeons::wailing_caverns::escort::start(ctx, &creature, player);
        }
    }
    crate::creatures::artorius::begin(ctx, &creature, invoker);
    if let Some(player) = invoker {
        if creature.map_id == 409 && creature.entry == 12018 {
            crate::instance::molten_core::ragnaros::begin_summoning(ctx, &creature, player);
        }
        if creature.map_id == 209 && matches!(creature.entry, 7604 | 7607) {
            dungeons::zulfarrak::select(ctx, &creature, player);
        }
    }
    if creature.entry == 16230 && event == 7166 && data == 0 && !creature.dead {
        if let Some(player) = invoker {
            super::scourge::disrupt(ctx, &creature, player);
        }
    }
    // Map events have no invoker. Command 85 supplies its final target.
    // OnScriptEventHappened checks both fields before ProcessEvent runs any guards.
    let context = edge_context(
        ctx,
        EventKind::OnScriptEvent(super::model::ScriptEventCondition { id: event, data }),
        creature_guid,
        invoker.filter(|&guid| crate::pass::unit(ctx, guid).is_some()),
        None,
        (creature.target_guid != 0).then_some(creature.target_guid),
        false,
    );
    // A script can send the same event straight back before its cooldown is written.
    thread_local! {
        static ACTIVE:std::cell::RefCell<Vec<(u64,u32,u32)>>=const{std::cell::RefCell::new(Vec::new())};
    }
    ACTIVE.with(|stack| {
        let key = (creature_guid, event, data);
        if stack.borrow().len() >= 16 || stack.borrow().contains(&key) {
            return;
        }
        stack.borrow_mut().push(key);
        super::evaluate_context(ctx, EventAiRequest::Edge(context));
        stack.borrow_mut().pop();
    });
}

pub(crate) fn eventai_on_receive_emote(
    ctx: &ReducerContext,
    creature_guid: u64,
    invoker_guid: u64,
    emote_id: u32,
) {
    let Some(creature) = ctx.db.game_world_entity().guid().find(creature_guid) else {
        return;
    };
    if creature.dead || !runs_eventai(ctx, &creature) {
        return;
    }
    if creature.entry == crate::creatures::chicken::ENTRY {
        crate::creatures::chicken::receive(ctx, creature, invoker_guid, emote_id);
        return;
    }
    if creature.entry == crate::creatures::plucky::ENTRY {
        crate::creatures::plucky::receive(ctx, creature, invoker_guid, emote_id);
        return;
    }
    if creature.entry == crate::creatures::kwee::ENTRY {
        crate::creatures::kwee::receive(ctx, &creature, invoker_guid, emote_id);
        return;
    }
    let mut context = edge_context(
        ctx,
        EventKind::OnReceiveEmote,
        creature_guid,
        Some(invoker_guid),
        None,
        (creature.target_guid != 0).then_some(creature.target_guid),
        false,
    );
    if creature.map_id == 329
        && creature.instance_id != 0
        && matches!(creature.entry, 10384 | 10385)
    {
        crate::instance::stratholme::residents::emote(ctx, creature, invoker_guid, emote_id);
    }
    context.emote_id = Some(emote_id);
    super::evaluate_context(ctx, EventAiRequest::Edge(context));
}

/// Unit::CombatStop calls the AI after AttackStop, while the old phase and combat flag
/// are still visible. Merely expiring the combat flag does not call OnCombatStop.
pub(crate) fn on_combat_stop(ctx: &ReducerContext, guid: u64) {
    let Some(unit) = ctx.db.game_world_entity().guid().find(guid) else {
        return;
    };
    if unit.in_combat() && !unit.dead {
        super::mobility::combat_changed(ctx, guid);
    }
    if crate::creatures::training_dummy::matches_template(ctx, &unit) {
        crate::creatures::training_dummy::forget(ctx, guid);
    }
    crate::creatures::chicken::reset(ctx, &unit);
    crate::instance::molten_core::ragnaros::reset(ctx, &unit);
    if unit.in_combat() && runs_eventai(ctx, &unit) {
        // CreatureEventAI::OnCombatStop resets the base switch before leave
        // actions run. A leave action can then set it for the next pull.
        let states = ctx.db.game_creature_ai_state();
        if let Some(mut state) = states.creature_guid().find(guid) {
            if state.melee_explicit.take().is_some() {
                states.creature_guid().update(state);
            }
        }
        evaluate_edge(ctx, EventKind::OnLeaveCombat, guid, None, None, None, false);
    }
}

fn formation_home(ctx: &ReducerContext, member: &WorldEntity) -> Option<Home> {
    let (slot, leader) = crate::creatures::patrol::formation(ctx, member)?;
    if super::movement::intent_of(ctx, member).is_some_and(|intent| intent.idle_active) {
        return None;
    }
    let leader = crate::pass::unit(ctx, leader?)?;
    let pos = crate::world::position(ctx, &leader);
    let origin = Point {
        x: pos.x,
        y: pos.y,
        z: pos.z,
    };
    let at = formation_slot(origin, pos.orientation, slot.distance, slot.angle);
    let at =
        crate::creatures::patrol::ground_slot(ctx, member.map_id, member.instance_id, origin, at);
    Some(Home::fixed(at))
}

/// Returns the arrival of a creature that evaded at home; the caller passes it to
/// `eventai_arrived_home` once the creature is reset.
pub(crate) fn eventai_on_evade(ctx: &ReducerContext, creature_guid: u64) -> Option<HomeArrival> {
    super::mobility::combat_changed(ctx, creature_guid);
    crate::spell::source_behavior::remove_auras_on_evade(ctx, creature_guid);
    let creature = ctx.db.game_world_entity().guid().find(creature_guid)?;
    if crate::encounter::dungeons::blackrock_spire::stadium::evade(ctx, &creature) {
        return None;
    }
    crate::creatures::silithus::reset(ctx, &creature);
    crate::instance::molten_core::ragnaros::reset(ctx, &creature);
    if creature.entry == crate::creatures::jail_break::REGINALD {
        crate::spell::strip_spell_auras(ctx, creature.guid, &[15167]);
    }
    if creature.entry == 9237 {
        crate::creatures::presentation::wear_template_equipment(ctx, &creature, creature.entry);
    }
    if creature.entry == daphne::ENTRY {
        daphne::evade(ctx, creature_guid);
    }
    if creature.entry == rinji::ENTRY {
        rinji::evade(ctx, creature_guid);
    }
    if creature.entry == crate::creatures::solenor::ENTRY && !creature.dead {
        crate::creatures::solenor::reset(ctx, creature_guid);
    }
    darkshore_follow::evade(ctx, &creature);
    crate::creatures::quest_releases::evade(ctx, &creature);
    crate::creatures::stormwind_duels::reset(ctx, &creature);
    if crate::creatures::faulk::reset(ctx, &creature) {
        return None;
    }
    if matches!(creature.entry, 12920 | 12939) {
        crate::creatures::triage::forget(ctx, creature_guid);
    }
    if creature.entry == crate::creatures::cleaner::ENTRY && !creature.dead {
        crate::creatures::cleaner::reset(ctx, &creature, true);
        return None;
    }
    crate::creatures::chicken::reset(ctx, &creature);
    crate::creatures::jeevee::reset(ctx, &creature);
    tapoke::friend_reset(ctx, &creature);
    crate::creatures::cycle::lorik::upkeep(ctx, &creature);
    if creature.entry == crate::creatures::plucky::ENTRY && !creature.dead {
        crate::creatures::plucky::reset(ctx, creature_guid);
    }
    crate::creatures::anubisath::reset(ctx, &creature);
    crate::creatures::alterac_command::reset(ctx, &creature);
    crate::creatures::alterac_troops::reset(ctx, &creature);
    crate::creatures::death_talon::reset(ctx, &creature);
    crate::creatures::naxx_hazards::reset(ctx, &creature);
    if matches!(creature.entry, 16382 | 16394) {
        let _ = crate::spell::cast_triggered(
            ctx,
            creature.guid,
            28313,
            creature.level as u8,
            creature.guid,
        );
    }
    crate::creatures::brood_afflictions::reset(ctx, &creature);
    crate::creatures::brood_afflictions::reset_totem(ctx, &creature);
    crate::creatures::nefarian::reset(ctx, &creature);
    crate::creatures::doan::reset(ctx, &creature);
    crate::creatures::willey::evade(ctx, &creature);
    crate::creatures::ruins::wave_evade(ctx, &creature);
    crate::creatures::maleki::reset(ctx, &creature);
    crate::creatures::bat_rider::reset(ctx, &creature);
    crate::creatures::smite::reset(ctx, &creature);
    crate::creatures::students::reset(ctx, &creature);
    crate::creatures::dathrohan::reset(ctx, &creature);
    crate::creatures::wing_buffet::reset(ctx, &creature);
    crate::creatures::plugger::reset(ctx, &creature);
    crate::creatures::dire_maul_brute::reset(ctx, &creature);
    crate::creatures::dark_touched::reset(ctx, &creature);
    crate::creatures::wyrmthalak::reset(ctx, &creature);
    crate::creatures::clockwork::on_evade(ctx, &creature);
    crate::creatures::u2_d::alterac_spell(ctx, &creature, false);
    crate::creatures::u2_d::reset_alzzin(ctx, &creature);
    crate::creatures::vekniss::reset(ctx, &creature);
    crate::creatures::aq_actors::reset(ctx, &creature);
    crate::creatures::u2_e::reset(ctx, &creature);
    if crate::creatures::maws::reset(ctx, &creature) {
        return None;
    }
    crate::creatures::regional_ai::reset(ctx, &creature);
    crate::creatures::renataki::reset(ctx, &creature);
    crate::creatures::stratholme_named::anastari::reset(ctx, creature.entry, creature.guid);
    crate::creatures::mandokir::reset(ctx, &creature);
    crate::creatures::arlokk::reset(ctx, &creature);
    crate::creatures::venoxis::reset(ctx, &creature);
    crate::creatures::vaelastrasz::reset(ctx, &creature);
    crate::creatures::viscidus::reset(ctx, &creature);
    crate::creatures::twins::reset(ctx, &creature);
    crate::creatures::ruins::reset(ctx, &creature);
    aq_trash::reset(ctx, &creature);
    if creature.map_id == 109 && creature.instance_id != 0 && matches!(creature.entry, 8440 | 8443)
    {
        dungeons::sunken_temple::hakkar::open_doors(ctx, creature.instance_id);
    }
    if creature.dead || !runs_eventai(ctx, &creature) {
        return None;
    }
    if creature.entry == obsidion::OBSIDION {
        obsidion::reset(ctx, creature_guid);
    }
    if creature.entry == 15224 {
        crate::creatures::nightmare::reset_fog(ctx, creature_guid);
    }
    if matches!(creature.entry, 14887..=14890) {
        crate::creatures::nightmare::evade(ctx, &creature);
    }
    demetria::reset(ctx, &creature, false);
    crate::creatures::ahnqiraj::reset_moam(ctx, &creature);
    dungeons::scholomance::reset(ctx, &creature);
    crate::gameobject::named_use::boss_reset(ctx, &creature, false);
    crate::gameobject::ossirian::reset(ctx, creature.instance_id, creature.entry);
    crate::creatures::onyxia::evade(ctx, &creature);
    crate::creatures::ouro::evade(ctx, &creature);
    if crate::creatures::blackwing::reset(ctx, &creature) {
        return None;
    }
    crate::instance::blackwing_lair::evade(ctx, &creature);
    dungeons::naxxramas::evade(ctx, &creature);
    if creature.map_id == 329 {
        crate::instance::stratholme::residents::reset(ctx, &creature, false);
    }
    if creature.entry == blackrock_depths::MAGMUS {
        blackrock_depths::boss_event(ctx, &creature, EncounterSignal::Fail);
    }
    evaluate_edge(
        ctx,
        EventKind::OnEvade,
        creature_guid,
        None,
        None,
        (creature.target_guid != 0).then_some(creature.target_guid),
        false,
    );
    if super::saurfang::resume(ctx, &creature) {
        return None;
    }
    move_targeted_home(ctx, &creature)
}

pub(in crate::creatures) fn script_evade(ctx: &ReducerContext, guid: u64, combat_only: bool) {
    if !combat_only {
        super::movement::resume_escort(ctx, guid);
    }
    crate::combat::swing::stop_casting_for_evade(ctx, guid);
    crate::combat::disengage(ctx, guid);
    if !combat_only && !crate::creatures::silithus::idle_on_evade(ctx, guid) {
        if let Some(arrival) = eventai_on_evade(ctx, guid) {
            eventai_arrived_home(ctx, guid, arrival);
        }
    }
}

fn interrupted_home(start: Option<CreaturePathPoint>) -> Option<Home> {
    start.map(|p| {
        Home::fixed(Point {
            x: p.x,
            y: p.y,
            z: p.z,
        })
    })
}

#[test]
fn evade_returns_to_the_interrupted_route_at_its_original_height() {
    let home = interrupted_home(Some(CreaturePathPoint {
        x: 5.,
        y: 8.,
        z: 13.,
    }))
    .unwrap();
    assert_eq!(
        home.at,
        Point {
            x: 5.,
            y: 8.,
            z: 13.
        }
    );
    assert!(!home.wanders);
    assert!(interrupted_home(None).is_none());
}

// HOME_MOTION_TYPE returns without clearing combat or sending another evade event.
pub(super) fn move_targeted_home(
    ctx: &ReducerContext,
    creature: &WorldEntity,
) -> Option<HomeArrival> {
    let creature_guid = creature.guid;
    // MotionMaster::MoveTargetedHome follows a remembered escort instead of going home.
    if super::movement::resume_escort(ctx, creature_guid) {
        return None;
    }
    let formation = formation_home(ctx, creature).or_else(|| {
        let states = ctx.db.game_creature_ai_state();
        let mut state = states.creature_guid().find(creature_guid)?;
        // An escort also returns to combat start when attacked during a waypoint wait.
        use crate::creatures::ignatz::game_ignatz_escort;
        if !state.interrupted_route
            && ctx
                .db
                .game_ignatz_escort()
                .actor()
                .find(creature_guid)
                .is_none()
        {
            return None;
        }
        state.interrupted_route = false;
        let start = state.combat_start.take();
        states.creature_guid().update(state);
        interrupted_home(start)
    });
    let home = formation.or_else(|| crate::creatures::patrol::return_point(ctx, creature_guid))?;
    if crate::creatures::patrol::can_stay(ctx, creature, home) {
        return Some(HomeArrival);
    }
    await_arrival(ctx, creature_guid, formation.map(|home| home.at));
    None
}

/// A natural combat exit already cleared its combat flag and references.
pub(crate) fn eventai_on_left_combat(ctx: &ReducerContext, creature: &WorldEntity) {
    if creature.dead
        || !runs_eventai(ctx, creature)
        || super::movement::returning_home(ctx, creature.guid)
    {
        return;
    }
    crate::combat::swing::evade_group_peers(ctx, creature);
    crate::combat::swing::stop_casting_for_evade(ctx, creature.guid);
    crate::combat::swing::finish_evade(ctx, creature.guid);
}

pub(crate) fn await_arrival(ctx: &ReducerContext, creature_guid: u64, formation: Option<Point>) {
    let returning = ctx.db.game_creature_ai_returning_home();
    if returning.creature_guid().find(creature_guid).is_none() {
        returning.insert(CreatureAiReturningHome {
            creature_guid,
            rests: false,
            formation_reset: formation.map(|at| CreaturePathPoint {
                x: at.x,
                y: at.y,
                z: at.z,
            }),
        });
    }
}

pub(crate) fn eventai_arrived_home(
    ctx: &ReducerContext,
    creature_guid: u64,
    _arrival: HomeArrival,
) {
    crate::creatures::patrol::resume(ctx, creature_guid);
    // vmangos `HomeMovementGenerator::Finalize` restores the rest state before `JustReachedHome`.
    crate::creatures::presentation::restore_temporary_faction(ctx, creature_guid, true);
    crate::creatures::rest::take_back(ctx, creature_guid);
    if let Some(unit) = ctx.db.game_world_entity().guid().find(creature_guid) {
        crate::creatures::alterac_troops::reached_home(ctx, &unit);
    }
    super::saurfang::ready(ctx, creature_guid);
    dungeons::temple::twin_home(ctx, creature_guid);
    crate::instance::molten_core::ragnaros::reached_home(ctx, creature_guid);
    crate::creatures::simone::reached_home(ctx, creature_guid);
    crate::creatures::didier::reached_home(ctx, creature_guid);
    crate::creatures::magrami::reached_home(ctx, creature_guid);
    crate::creatures::u2_e::naxx::reached_home(ctx, creature_guid);
    crate::creatures::stormwind_duels::reached_home(ctx, creature_guid);
    crate::creatures::stitches::blomberg::reached_home(ctx, creature_guid);
    encounter_combat(ctx, creature_guid, None);
    fire_reached_home(ctx, creature_guid);
}

pub(crate) fn eventai_on_reached_home(ctx: &ReducerContext, creature_guid: u64) {
    if ctx
        .db
        .game_creature_ai_returning_home()
        .creature_guid()
        .delete(creature_guid)
    {
        eventai_arrived_home(ctx, creature_guid, HomeArrival);
    }
}

fn fire_reached_home(ctx: &ReducerContext, creature_guid: u64) {
    evaluate_edge(
        ctx,
        EventKind::OnReachedHome,
        creature_guid,
        None,
        None,
        None,
        false,
    );
}

pub(crate) fn eventai_on_receive_ai_event(
    ctx: &ReducerContext,
    creature_guid: u64,
    invoker_guid: Option<u64>,
    sender_guid: u64,
    kind: super::AiEventKind,
) {
    let current_target_guid = ctx
        .db
        .game_melee_attack()
        .attacker_guid()
        .find(creature_guid)
        .map(|fight| fight.target_guid);
    let mut context = edge_context(
        ctx,
        EventKind::OnReceiveAiEvent,
        creature_guid,
        invoker_guid,
        None,
        current_target_guid,
        false,
    );
    context.ai_sender_guid = Some(sender_guid);
    context.ai_event = Some(kind);
    super::evaluate_context(ctx, EventAiRequest::Edge(context));
}

pub(crate) fn send_relay_ai_event(
    ctx: &ReducerContext,
    source_guid: u64,
    invoker_guid: u64,
    kind: super::AiEventKind,
    radius_yd: u32,
) -> Result<(), String> {
    let source = ctx
        .db
        .game_world_entity()
        .guid()
        .find(source_guid)
        .filter(|creature| runs_eventai(ctx, creature))
        .ok_or_else(|| format!("relay AI-event source {source_guid} is unavailable"))?;
    if ctx
        .db
        .game_world_entity()
        .guid()
        .find(invoker_guid)
        .is_none()
    {
        return Err(format!(
            "relay AI-event invoker {invoker_guid} is unavailable"
        ));
    }
    let recipients = if radius_yd == 0 {
        vec![source_guid]
    } else {
        let radius = radius_yd as f32;
        let radius_sq = radius * radius;
        let source_at = crate::world::position(ctx, &source);
        let mut guids = crate::helpers::entities_near(
            ctx,
            source.map_id,
            source.instance_id,
            source_at.x,
            source_at.y,
            radius,
        )
        .into_iter()
        .filter(|candidate| {
            runs_eventai(ctx, candidate)
                && !candidate.dead
                && crate::world::position(ctx, candidate).dist_sq(&source_at) <= radius_sq
        })
        .map(|candidate| candidate.guid)
        .collect::<Vec<_>>();
        guids.sort_unstable();
        guids.dedup();
        guids
    };
    for recipient in recipients {
        eventai_on_receive_ai_event(ctx, recipient, Some(invoker_guid), source_guid, kind);
    }
    Ok(())
}

pub(crate) fn eventai_on_target_not_reachable(ctx: &ReducerContext, creature_guid: u64) {
    let current_target_guid = ctx
        .db
        .game_melee_attack()
        .attacker_guid()
        .find(creature_guid)
        .map(|fight| fight.target_guid);
    evaluate_edge(
        ctx,
        EventKind::TargetNotReachable,
        creature_guid,
        None,
        None,
        current_target_guid,
        false,
    );
}

pub(crate) fn eventai_on_summoned(
    ctx: &ReducerContext,
    summoner_guid: u64,
    summon_guid: u64,
    summon_entry: u32,
) {
    use crate::encounter::dungeons::blackrock_spire::stadium;
    if summon_entry == stadium::REND {
        stadium::rider_summoned(ctx, summoner_guid, summon_guid);
    }
    crate::creatures::silithus_summons::on_summoned(ctx, summoner_guid, summon_guid, summon_entry);
    crate::creatures::sarilus::summoned(ctx, summoner_guid, summon_guid);
    if summon_entry == crate::creatures::ahnqiraj::MANA_FIEND {
        crate::creatures::ahnqiraj::fiend_summoned(ctx, summoner_guid, summon_guid);
    }
    if summon_entry == 12265 {
        crate::instance::molten_core::reactions::lava_spawn(ctx, summoner_guid, summon_guid);
    }
    let mut context = edge_context(
        ctx,
        EventKind::OnSummoned,
        summoner_guid,
        Some(summon_guid),
        None,
        None,
        false,
    );
    context.creature_entry = Some(summon_entry);
    super::evaluate_context(ctx, EventAiRequest::Edge(context));
}

pub(crate) fn reset_engagement(ctx: &ReducerContext, creature_guid: u64) {
    // An ordinary scripted follow ends with the chase. An escort resumes.
    super::movement::resume_escort(ctx, creature_guid);
    end_engagement(ctx, creature_guid, true);
}

/// Command 73 can follow a phase change in the same script, as in the Theramore guard.
pub(crate) fn end_scripted_combat(ctx: &ReducerContext, creature_guid: u64) {
    end_engagement(ctx, creature_guid, false);
}

fn end_engagement(ctx: &ReducerContext, creature_guid: u64, reset_phase: bool) {
    if ctx
        .db
        .game_creature_ai_reset_deferral()
        .creature_guid()
        .find(creature_guid)
        .is_some()
    {
        return;
    }
    let Some(creature) = ctx.db.game_world_entity().guid().find(creature_guid) else {
        return;
    };
    crate::instance::molten_core::core_hound::reset(ctx, &creature);
    crate::creatures::presentation::clear_relay_temporary_faction(ctx, creature_guid);
    if !runs_eventai(ctx, &creature) {
        return;
    }
    super::movement::reset_engagement(ctx, creature_guid);

    let definition = super::combat::definition_for(ctx, creature_guid);
    let known_rule_ids: HashSet<u64> = definition
        .rules
        .iter()
        .map(|rule| rule.source_rule_id)
        .collect();
    let engagement_rule_ids: HashSet<u64> = definition
        .rules
        .iter()
        .filter(|rule| rule.reset_at_combat_exit())
        .map(|rule| rule.source_rule_id)
        .collect();
    let keeps_phase = definition
        .rules
        .iter()
        .any(|rule| matches!(rule.execution, super::ExecutionPolicy::ScriptEvent(_)));
    let states = ctx.db.game_creature_ai_state();
    let engagement_id = states.creature_guid().find(creature_guid).map(|mut state| {
        state.engagement_id = state.engagement_id.saturating_add(1);
        // The invasion helpers keep their camp type and zap count until despawn.
        if reset_phase && !keeps_phase && !matches!(creature.entry, 16136 | 16172 | 16421) {
            state.phase = 0;
        }
        state.ranged_distance = 0.0;
        state.ranged_angle = 0.0;
        state.ranged_posture_active = false;
        let state = states.creature_guid().update(state);
        state.engagement_id
    });
    let rule_state = ctx.db.game_creature_ai_rule_state();
    for mut state in rule_state
        .by_creature()
        .filter(&creature_guid)
        .collect::<Vec<_>>()
    {
        if !known_rule_ids.contains(&state.source_rule_id)
            || engagement_rule_ids.contains(&state.source_rule_id)
        {
            rule_state.id().delete(state.id);
        } else if let Some(engagement_id) = engagement_id {
            state.engagement_id = engagement_id;
            rule_state.id().update(state);
        }
    }
}

/// Evaluates `OnSpawn` for a new creature. Without a rule for it and without AI state, the result
/// of that is only the adopted definition revision, so this does no more than adopt it.
pub(crate) fn evaluate_spawn<W: EventAiWorld>(
    world: &mut W,
    creature_guid: u64,
    context: impl FnOnce() -> EventContext,
) {
    let definition = world.eventai_definition(creature_guid);
    let has_spawn_rule = definition
        .rules
        .iter()
        .any(|rule| rule.event.kind() == EventKind::OnSpawn);
    if has_spawn_rule || world.eventai_creature_state(creature_guid) != CreatureState::default() {
        evaluate(world, EventAiRequest::Edge(context()));
    } else if definition.revision != DefinitionRevision::default() {
        world.adopt_eventai_revision(creature_guid, definition.revision);
    }
}

fn evaluate_edge(
    ctx: &ReducerContext,
    kind: EventKind,
    creature_guid: u64,
    invoker_guid: Option<u64>,
    event_target_guid: Option<u64>,
    current_target_guid: Option<u64>,
    assisted: bool,
) {
    super::evaluate_context(
        ctx,
        EventAiRequest::Edge(edge_context(
            ctx,
            kind,
            creature_guid,
            invoker_guid,
            event_target_guid,
            current_target_guid,
            assisted,
        )),
    );
}

fn edge_context(
    ctx: &ReducerContext,
    kind: EventKind,
    creature_guid: u64,
    invoker_guid: Option<u64>,
    event_target_guid: Option<u64>,
    current_target_guid: Option<u64>,
    assisted: bool,
) -> EventContext {
    let now_ms = crate::time::now_ms(ctx);
    EventContext {
        invoker_guid,
        invoker_is_player: invoker_guid.and_then(|guid| {
            ctx.db
                .game_world_entity()
                .guid()
                .find(guid)
                .map(|invoker| invoker.is_player())
        }),
        beneficiary_guid: invoker_guid.and_then(|guid| beneficiary_guid(ctx, guid)),
        spawner_guid: ctx
            .db
            .game_creature_ai_summon_origin()
            .creature_guid()
            .find(creature_guid)
            .map(|origin| origin.summoner_guid),
        event_target_guid,
        current_target_guid,
        assisted,
        ..EventContext::empty(kind, creature_guid, now_ms)
    }
}

fn beneficiary_guid(ctx: &ReducerContext, guid: u64) -> Option<u64> {
    let invoker = ctx.db.game_world_entity().guid().find(guid)?;
    (invoker.owner_guid != 0
        && ctx
            .db
            .game_world_entity()
            .guid()
            .find(invoker.owner_guid)
            .is_some())
    .then_some(invoker.owner_guid)
    .or(Some(invoker.guid))
}

pub(crate) fn reset_creature_lifecycle(ctx: &ReducerContext, creature_guid: u64) {
    crate::game_events::scourge::forget_capital(ctx, creature_guid);
    crate::creatures::artorius::forget(ctx, creature_guid);
    crate::creatures::scarlet_trainees::forget(ctx, creature_guid);
    crate::creatures::anubisath::forget(ctx, creature_guid);
    crate::creatures::alterac_command::forget(ctx, creature_guid);
    crate::creatures::alterac_troops::forget(ctx, creature_guid);
    crate::creatures::death_talon::forget(ctx, creature_guid);
    crate::creatures::viscidus::forget(ctx, creature_guid);
    crate::creatures::wing_buffet::forget(ctx, creature_guid);
    crate::creatures::maws::forget(ctx, creature_guid);
    crate::creatures::redpath::forget(ctx, creature_guid);
    crate::creatures::regional_ai::forget(ctx, creature_guid);
    crate::creatures::renataki::forget(ctx, creature_guid);
    crate::creatures::stratholme_named::anastari::forget(ctx, creature_guid);
    crate::creatures::mandokir::forget(ctx, creature_guid);
    crate::creatures::arlokk::forget(ctx, creature_guid);
    crate::creatures::ruins::forget(ctx, creature_guid);
    crate::creatures::presentation::clear_eventai_presentation(ctx, creature_guid);
    crate::creatures::distraction::clear(ctx, creature_guid);
    crate::creatures::distraction::clear_alert(ctx, creature_guid);
    super::targeted_emote::cancel(ctx, creature_guid);
    super::movement::drop_lifecycle(ctx, creature_guid);
    crate::creatures::patrol::forget(ctx, creature_guid);
    super::mobility::drop_forced_despawn(ctx, creature_guid);
    ctx.db
        .game_creature_ai_returning_home()
        .creature_guid()
        .delete(creature_guid);
    let rule_state = ctx.db.game_creature_ai_rule_state();
    for state in rule_state
        .by_creature()
        .filter(&creature_guid)
        .collect::<Vec<_>>()
    {
        rule_state.id().delete(state.id);
    }

    ctx.db
        .game_creature_ai_state()
        .creature_guid()
        .delete(creature_guid);
}
