pub(crate) mod named;
pub(crate) use named::darkmoon_chest;

use spacetimedb::{table, ReducerContext, Table};

use crate::actor::{ActionRefusal, ActionRefusalKind};
use crate::{game_area_trigger, game_world_entity};

#[table(accessor = game_areatrigger_locale)]
pub struct AreatriggerLocale {
    #[primary_key]
    pub key: u64,
    pub message: String,
}
crate::outside_table_catalog!(game_areatrigger_locale);

#[table(accessor = game_areatrigger_teleport)]
pub struct AreatriggerTeleport {
    #[primary_key]
    pub trigger_id: u32,
    pub target_map: u32,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub o: f32,
    pub name: String,
    /// vmangos `required_condition`, held by the Character entering; 0 for none.
    #[default(0)]
    pub condition_id: u32,
    #[default(0)]
    pub required_level: u32,
    #[default("")]
    pub message: String,
}

fn localized_refusal(
    fallback: String,
    base: &str,
    lookup: impl FnOnce() -> Option<String>,
) -> String {
    if base.is_empty() {
        return fallback;
    }
    lookup().filter(|s| !s.is_empty()).unwrap_or(fallback)
}

#[test]
fn portal_translation_only_replaces_an_authored_refusal() {
    let choose = |base, translated: Option<&str>| {
        localized_refusal("fallback".into(), base, || translated.map(str::to_owned))
    };
    assert_eq!(choose("base", Some("Übersetzung")), "Übersetzung");
    assert_eq!(choose("base", Some("")), "fallback");
    assert_eq!(choose("base", None), "fallback");
    assert_eq!(choose("", Some("unused")), "fallback");
}

impl AreatriggerTeleport {
    fn check_entry(&self, ctx: &ReducerContext, player: &crate::WorldEntity) -> Result<(), String> {
        let below_level = player.level < self.required_level;
        if (!below_level && self.condition_id == 0) || crate::auth::is_game_master(ctx, player.guid)
        {
            return Ok(());
        }
        if !below_level
            && crate::condition::Check::for_character(ctx, player.guid)
                .source(crate::condition::Party::Unit(player.guid))
                .holds(self.condition_id)
        {
            return Ok(());
        }
        // An unmet condition without a message silently refuses entry.
        if below_level && self.message.is_empty() {
            return Err(format!(
                "You must be at least level {} to enter.",
                self.required_level
            ));
        }
        Err(self.message.clone())
    }
}

#[derive(Clone, Copy)]
pub(crate) struct AreaTriggerRoute {
    pub source_map: u32,
    pub source_x: f32,
    pub source_y: f32,
    pub source_z: f32,
    pub target_map: u32,
    target_x: f32,
    target_y: f32,
    target_z: f32,
    target_o: f32,
    volume: AreaTriggerVolume,
}

impl AreaTriggerRoute {
    fn destination(self, instance_id: u64) -> crate::transfer::Destination {
        crate::transfer::Destination {
            map_id: self.target_map,
            instance_id,
            x: self.target_x,
            y: self.target_y,
            z: self.target_z,
            o: self.target_o,
        }
    }

    fn valid(self) -> bool {
        let coordinates = [
            self.source_x,
            self.source_y,
            self.source_z,
            self.target_x,
            self.target_y,
            self.target_z,
            self.target_o,
        ];
        coordinates.into_iter().all(f32::is_finite) && self.volume.valid()
    }

    pub(crate) fn contains(self, x: f32, y: f32, z: f32) -> bool {
        self.valid()
            && self
                .volume
                .contains([self.source_x, self.source_y, self.source_z], [x, y, z])
    }
}

#[derive(Clone, Copy)]
pub(crate) struct AreaTriggerVolume {
    radius: f32,
    length: f32,
    width: f32,
    height: f32,
    yaw: f32,
}

impl AreaTriggerVolume {
    pub(crate) fn of(trigger: &crate::config::GameAreaTrigger) -> Self {
        Self {
            radius: trigger.radius,
            length: trigger.box_length,
            width: trigger.box_width,
            height: trigger.box_height,
            yaw: trigger.box_yaw,
        }
    }

    fn valid(self) -> bool {
        [self.radius, self.length, self.width, self.height, self.yaw]
            .into_iter()
            .all(f32::is_finite)
            && (self.radius > 0.0
                || (self.radius == 0.0
                    && self.length > 0.0
                    && self.width > 0.0
                    && self.height > 0.0))
    }

    /// No point that it contains is farther from its origin on the ground.
    pub(crate) fn reach(self) -> f32 {
        if self.radius > 0. {
            self.radius
        } else {
            self.length.hypot(self.width) / 2.
        }
    }

    pub(crate) fn contains(self, origin: [f32; 3], point: [f32; 3]) -> bool {
        self.contains_with_tolerance(origin, point, 0.0)
    }

    pub(crate) fn contains_client_position(self, origin: [f32; 3], point: [f32; 3]) -> bool {
        // The client can send the trigger before its next movement update.
        self.contains_with_tolerance(origin, point, 5.0)
    }

    pub(crate) fn contains_with_tolerance(
        self,
        origin: [f32; 3],
        point: [f32; 3],
        tolerance: f64,
    ) -> bool {
        if !self.valid() || !origin.into_iter().chain(point).all(f32::is_finite) {
            return false;
        }
        let [dx, dy, dz] =
            std::array::from_fn(|index| f64::from(point[index]) - f64::from(origin[index]));
        if self.radius > 0.0 {
            return dx * dx + dy * dy + dz * dz <= (f64::from(self.radius) + tolerance).powi(2);
        }
        let (sin, cos) = f64::from(self.yaw).sin_cos();
        let local_x = dx * cos + dy * sin;
        let local_y = -dx * sin + dy * cos;
        local_x.abs() <= f64::from(self.length) / 2.0 + tolerance
            && local_y.abs() <= f64::from(self.width) / 2.0 + tolerance
            && dz.abs() <= f64::from(self.height) / 2.0 + tolerance
    }
}

#[cfg_attr(not(has_packages), allow(dead_code))]
pub(crate) fn area_trigger_route(
    ctx: &ReducerContext,
    trigger_id: u32,
) -> Option<AreaTriggerRoute> {
    portal_route(ctx, trigger_id).map(|(route, _)| route)
}

fn portal_route(
    ctx: &ReducerContext,
    trigger_id: u32,
) -> Option<(AreaTriggerRoute, AreatriggerTeleport)> {
    let volume = ctx.db.game_area_trigger().id().find(trigger_id)?;
    let teleport = ctx
        .db
        .game_areatrigger_teleport()
        .trigger_id()
        .find(trigger_id)?;
    let route = AreaTriggerRoute {
        source_map: volume.map_id,
        source_x: volume.x,
        source_y: volume.y,
        source_z: volume.z,
        target_map: teleport.target_map,
        target_x: teleport.x,
        target_y: teleport.y,
        target_z: teleport.z,
        target_o: teleport.o,
        volume: AreaTriggerVolume::of(&volume),
    };
    route.valid().then_some((route, teleport))
}

pub(crate) fn area_trigger_destination(
    ctx: &ReducerContext,
    trigger: u32,
    player: &crate::WorldEntity,
) -> Result<crate::transfer::Destination, String> {
    let (route, portal) = portal_route(ctx, trigger).ok_or("AreaTrigger route is missing")?;
    let at = crate::world::position(ctx, player);
    if route.source_map != player.map_id || !route.contains(at.x, at.y, at.z) {
        return Err("Character is outside the AreaTrigger".into());
    }
    portal
        .check_entry(ctx, player)
        .map_err(|_| "Character does not meet the portal requirements")?;
    Ok(route.destination(0))
}

#[cfg_attr(not(has_packages), allow(dead_code))]
pub(crate) fn enter_sessionless_areatrigger(
    ctx: &ReducerContext,
    character_guid: u64,
    trigger_id: u32,
    expected_map: u32,
    expected_instance: u64,
    controller_generation: u64,
) -> Result<u64, ActionRefusal> {
    crate::sessionless::transfer_authority_gate(ctx, character_guid)?;
    crate::sessionless::action_gate(ctx, character_guid)?;
    let (route, portal) = portal_route(ctx, trigger_id).ok_or_else(|| {
        ActionRefusal::new(
            ActionRefusalKind::MissingResource,
            format!("AreaTrigger {trigger_id} has no imported route"),
        )
    })?;
    if route.target_map != expected_map
        || (crate::instance::is_dungeon_map(expected_map) && expected_instance == 0)
        || (!crate::instance::is_dungeon_map(expected_map) && expected_instance != 0)
    {
        return Err(ActionRefusal::new(
            ActionRefusalKind::OtherPartition,
            "AreaTrigger does not enter the expected party partition",
        ));
    }
    if let Some(relocation_id) = crate::sessionless::completed_relocation(
        ctx,
        character_guid,
        trigger_id,
        (expected_map, expected_instance),
        controller_generation,
    ) {
        return Ok(relocation_id);
    }
    let entity = crate::helpers::live_entity(ctx, character_guid).map_err(|_| {
        ActionRefusal::new(ActionRefusalKind::MissingActor, "Character is not in world")
    })?;
    if entity.dead {
        return Err(ActionRefusal::new(
            ActionRefusalKind::DeadActor,
            "dead Characters cannot enter an AreaTrigger",
        ));
    }
    if crate::taxi::is_in_flight(ctx, character_guid)
        || crate::spell::is_action_blocked(ctx, character_guid)
    {
        return Err(ActionRefusal::new(
            ActionRefusalKind::CannotAct,
            "Character cannot enter an AreaTrigger",
        ));
    }
    if route.source_map != entity.map_id {
        return Err(ActionRefusal::new(
            ActionRefusalKind::OtherPartition,
            "AreaTrigger is on another map",
        ));
    }
    let at = crate::world::position(ctx, &entity);
    if !route.contains(at.x, at.y, at.z) {
        return Err(ActionRefusal::new(
            ActionRefusalKind::OutOfRange,
            "Character is outside the AreaTrigger",
        ));
    }
    if portal.check_entry(ctx, &entity).is_err() {
        return Err(ActionRefusal::new(
            ActionRefusalKind::CannotAct,
            "Character does not meet the portal requirements",
        ));
    }
    if crate::instance::is_dungeon_map(expected_map) {
        let party_member_at_destination = crate::group::has_known_party_member_in_partition(
            ctx,
            character_guid,
            (expected_map, expected_instance),
        )
        .map_err(|_| {
            ActionRefusal::new(
                ActionRefusalKind::OtherPartition,
                "party partition facts are unavailable",
            )
        })?;
        if !party_member_at_destination {
            return Err(ActionRefusal::new(
                ActionRefusalKind::OtherPartition,
                "no party member is certified in the expected partition",
            ));
        }
    }
    crate::world::teleport_gate(ctx, character_guid, expected_map, expected_instance)?;
    let destination_instance = if crate::instance::is_dungeon_map(expected_map) {
        crate::instance::admit_existing_party_instance(
            ctx,
            character_guid,
            expected_map,
            expected_instance,
        )
        .map_err(|detail| ActionRefusal::new(ActionRefusalKind::CannotAct, detail))?
    } else {
        0
    };
    let locked = crate::raid_lockout::locked_run(ctx, character_guid, expected_map)
        .is_some_and(|run| run == destination_instance);
    if destination_instance != expected_instance && !locked {
        return Err(ActionRefusal::new(
            ActionRefusalKind::OtherPartition,
            "AreaTrigger resolves to a different party instance",
        ));
    }
    crate::sessionless::relocate(
        ctx,
        character_guid,
        trigger_id,
        route.destination(destination_instance),
        controller_generation,
    )
}

pub(crate) fn request_enter_areatrigger(
    ctx: &ReducerContext,
    character_guid: u64,
    trigger_id: u32,
) -> Result<(), crate::Refusal> {
    let actor = crate::helpers::live_entity(ctx, character_guid)?;
    let trigger = ctx
        .db
        .game_area_trigger()
        .id()
        .find(trigger_id)
        .ok_or("AreaTrigger is unavailable")?;
    if actor.map_id != trigger.map_id
        || !AreaTriggerVolume::of(&trigger).contains_client_position(
            [trigger.x, trigger.y, trigger.z],
            {
                let at = crate::world::position(ctx, &actor);
                [at.x, at.y, at.z]
            },
        )
    {
        return Err("Character is outside the AreaTrigger".into());
    }
    apply_enter_areatrigger(ctx, character_guid, trigger_id);
    Ok(())
}

// Longer than any chain of dungeon entrances, so a cyclic import cannot loop.
const MAX_LINKED_DUNGEONS: usize = 4;

/// Every portal into `map_id`, with the map its AreaTrigger stands on.
fn entrances(ctx: &ReducerContext, map_id: u32) -> Vec<(AreatriggerTeleport, u32)> {
    ctx.db
        .game_areatrigger_teleport()
        .iter()
        .filter(|portal| portal.target_map == map_id)
        .filter_map(|portal| {
            let trigger = ctx.db.game_area_trigger().id().find(portal.trigger_id)?;
            Some((portal, trigger.map_id))
        })
        .collect()
}

fn map_entrance(ctx: &ReducerContext, map_id: u32) -> Option<AreatriggerTeleport> {
    entrances(ctx, map_id)
        .into_iter()
        .map(|(entrance, _)| entrance)
        .min_by_key(|entrance| entrance.trigger_id)
}

/// vmangos Player::ResurrectUsingRequestData tries GetMapEntranceTrigger, then GetGoBackTrigger.
pub(crate) fn resurrection_entrance(
    ctx: &ReducerContext,
    map_id: u32,
) -> Option<AreatriggerTeleport> {
    map_entrance(ctx, map_id).or_else(|| {
        let outside =
            u32::try_from(crate::instance::dungeon_row(ctx, map_id)?.ghost_entrance_map).ok()?;
        entrances(ctx, outside)
            .into_iter()
            .filter(|(_, from)| *from == map_id)
            .map(|(exit, _)| exit)
            .min_by_key(|exit| exit.trigger_id)
    })
}

/// The dungeon `map_id` lies behind: its imported parent, else the one an entrance stands in.
fn outer_dungeon(ctx: &ReducerContext, map_id: u32) -> Option<u32> {
    let map = crate::instance::dungeon_row(ctx, map_id)?;
    if map.parent != 0 {
        return Some(map.parent);
    }
    entrances(ctx, map_id)
        .into_iter()
        .filter(|(_, from)| *from != map_id && crate::instance::dungeon_row(ctx, *from).is_some())
        .min_by_key(|(entrance, _)| entrance.trigger_id)
        .map(|(_, from)| from)
}

fn is_on_the_way_to(
    dungeon: u32,
    corpse_map: u32,
    outer_dungeon: impl Fn(u32) -> Option<u32>,
) -> bool {
    let mut map = corpse_map;
    for _ in 0..MAX_LINKED_DUNGEONS {
        if map == dungeon {
            return true;
        }
        let Some(outer) = outer_dungeon(map) else {
            break;
        };
        map = outer;
    }
    false
}

/// The portal a dead Character takes, or `None` once it has been told it cannot enter.
fn dead_character_portal(
    ctx: &ReducerContext,
    character_guid: u64,
    portal: AreatriggerTeleport,
) -> Option<AreatriggerTeleport> {
    let Some(dungeon) = crate::instance::dungeon_row(ctx, portal.target_map) else {
        return Some(portal);
    };
    if let Some(corpse_map) = crate::corpse::resurrectable_corpse_map(ctx, character_guid) {
        if corpse_map == dungeon.id {
            return Some(portal);
        }
        if is_on_the_way_to(dungeon.id, corpse_map, |map| outer_dungeon(ctx, map)) {
            // vmangos `ObjectMgr::GetMapEntranceTrigger` takes the lowest trigger id.
            return Some(map_entrance(ctx, corpse_map).unwrap_or(portal));
        }
    }
    crate::native::battleground::area_trigger_message(
        ctx,
        character_guid,
        &format!("You cannot enter {} while in ghost form.", dungeon.name),
    );
    None
}

// These named scripts complete event-only quests before looking for nearby NPCs.
// Neither quest has an areatrigger_involvedrelation row.
const EVENT_TRIGGERS: [(u32, u32); 2] = [
    (171, 273),   // at_huldar_miran
    (1667, 1265), // at_sentry_point
];

pub(crate) fn requires_trigger_event(quest: u32) -> bool {
    EVENT_TRIGGERS.iter().any(|&(_, entry)| entry == quest)
        || named::CHILDRENS_WEEK
            .iter()
            .any(|&(_, _, entry)| entry == quest)
}

#[derive(Debug, PartialEq, Eq)]
enum TriggerCredit {
    Event(u32),
    Kill(u32),
}

fn scripted_credit(
    trigger: u32,
    dead: bool,
    is_game_master: impl FnOnce() -> bool,
    incomplete: impl FnOnce(u32) -> bool,
) -> Option<TriggerCredit> {
    // at_ravenholdt checks only the quest status, even for ghosts and GMs.
    if trigger == 3066 {
        return incomplete(6681).then_some(TriggerCredit::Kill(13936));
    }
    let &(_, quest) = EVENT_TRIGGERS.iter().find(|&&(id, _)| id == trigger)?;
    (!dead && !is_game_master() && incomplete(quest)).then_some(TriggerCredit::Event(quest))
}

// Map::StartAreaTriggerScript shares the timer among all entrants to one map instance.
// A trigger id identifies its map. Different triggers can start the same script.
#[table(accessor = game_area_trigger_cooldown)]
pub struct AreaTriggerCooldown {
    #[primary_key]
    pub key: u128,
    #[index(btree)]
    pub instance_id: u64,
    pub ready_at_secs: u64,
}

/// `unloaded` keeps what vmangos saves with the run: `instance_blackrock_depths::Save` writes
/// TYPE_BRIDGE.
pub(crate) fn clear_instance_cooldowns(ctx: &ReducerContext, instance_id: u64, unloaded: bool) {
    let timers = ctx.db.game_area_trigger_cooldown();
    let bridge = cooldown_key(instance_id, named::blackrock::BRIDGE_TRIGGER);
    let saved = timers.key().find(bridge).filter(|_| unloaded);
    timers.instance_id().delete(instance_id);
    if let Some(saved) = saved {
        timers.insert(saved);
    }
}

fn cooldown_key(instance_id: u64, trigger_id: u32) -> u128 {
    (u128::from(instance_id) << 32) | u128::from(trigger_id)
}

fn trigger_on_cooldown(ctx: &ReducerContext, instance_id: u64, trigger_id: u32) -> bool {
    ctx.db
        .game_area_trigger_cooldown()
        .key()
        .find(cooldown_key(instance_id, trigger_id))
        .is_some_and(|row| row.ready_at_secs > crate::time::now_secs(ctx))
}

fn take_trigger_cooldown(
    ctx: &ReducerContext,
    instance_id: u64,
    trigger_id: u32,
    seconds: u32,
) -> bool {
    if seconds == 0 {
        return true;
    }
    let timers = ctx.db.game_area_trigger_cooldown();
    let key = cooldown_key(instance_id, trigger_id);
    let now = crate::time::now_secs(ctx);
    let timer = AreaTriggerCooldown {
        key,
        instance_id,
        ready_at_secs: now + u64::from(seconds),
    };
    match timers.key().find(key) {
        Some(old) if old.ready_at_secs > now => return false,
        Some(_) => timers.key().update(timer),
        None => timers.insert(timer),
    };
    true
}

fn start_trigger_script(ctx: &ReducerContext, player: &crate::WorldEntity, trigger_id: u32) {
    let player_guid = player.guid;
    let trigger = ctx.db.game_area_trigger().id().find(trigger_id);
    let script_id = trigger.as_ref().map_or(0, |row| row.script_id);
    // Legacy direct entries may lack a volume row.
    if trigger.is_none() && trigger_id == 3626 {
        crate::creatures::blackwing::enter_vael_room(ctx, player);
    }
    let mut handler = trigger_id;
    if let Some(trigger) = trigger {
        handler = named::handler(&trigger.script_name, trigger_id);
        if player.instance_id != 0
            && !crate::encounter::dungeons::script_enabled(ctx, player.map_id)
        {
            handler = 0;
        }
        if trigger.condition_id != 0
            && !crate::condition::Check::for_character(ctx, player_guid)
                .source(crate::condition::Party::Unit(player_guid))
                .holds(trigger.condition_id)
        {
            return;
        }
        if !take_trigger_cooldown(ctx, player.instance_id, trigger_id, trigger.cooldown)
            || named::run(ctx, player, &trigger, handler)
        {
            return;
        }
    }
    // Map::StartAreaTriggerScript precedes the ordinary exploration objective.
    match scripted_credit(
        handler,
        player.dead,
        || crate::auth::is_game_master(ctx, player_guid),
        |quest| crate::quest::quest_is_incomplete(ctx, player_guid, quest),
    ) {
        Some(TriggerCredit::Event(quest)) => {
            crate::quest::event_happened(ctx, player_guid, quest);
            if named::after_event_credit(ctx, player, handler) {
                return;
            }
        }
        Some(TriggerCredit::Kill(entry)) => {
            crate::quest::on_creature_killed(ctx, player_guid, entry)
        }
        None => {}
    }
    if script_id != 0 {
        crate::creatures::start_script(
            ctx,
            lyracore_shared::eventai::ScriptTable::AreaTrigger,
            script_id,
            player_guid,
            player_guid,
        );
    }
}

// A trigger may grant exploration credit and teleport; both effects are independent.
pub(crate) fn apply_enter_areatrigger(ctx: &ReducerContext, player_guid: u64, trigger_id: u32) {
    if crate::taxi::is_in_flight(ctx, player_guid) {
        return;
    }
    let Some(player) = ctx.db.game_world_entity().guid().find(player_guid) else {
        return;
    };
    if trigger_id == 522 && !crate::creatures::affray::start(ctx, &player) {
        return;
    }
    start_trigger_script(ctx, &player, trigger_id);

    let dead = player.dead;
    // vmangos credits an exploration objective to a living Character only.
    if !dead {
        crate::quest::on_areatrigger_entered(ctx, player_guid, trigger_id);
    }
    if crate::rest::enter_tavern(ctx, player_guid, trigger_id) {
        return;
    }
    if crate::battleground::area_trigger_entered(ctx, player_guid, trigger_id) {
        return;
    }
    if crate::pvp::silithyst::collect(ctx, &player, trigger_id) {
        return;
    }
    let portal = ctx
        .db
        .game_areatrigger_teleport()
        .trigger_id()
        .find(trigger_id);
    let portal = match portal {
        Some(portal) if dead => dead_character_portal(ctx, player_guid, portal),
        portal => portal,
    };
    let Some(portal) = portal else {
        return;
    };
    if let Err(message) = portal.check_entry(ctx, &player) {
        if !message.is_empty() {
            // HandleAreaTriggerOpcode uses the packet id even when a ghost's
            // destination has been redirected to a different entrance.
            let message = localized_refusal(message, &portal.message, || {
                let locale = crate::native::world_session(ctx, player_guid)?.locale;
                if locale == 0 {
                    return None;
                }
                ctx.db
                    .game_areatrigger_locale()
                    .key()
                    .find((u64::from(trigger_id) << 8) | u64::from(locale))
                    .map(|row| row.message)
            });
            crate::native::battleground::area_trigger_message(ctx, player_guid, &message);
        }
        return;
    }
    let AreatriggerTeleport {
        target_map,
        x,
        y,
        z,
        o,
        ..
    } = portal;
    crate::corpse::revive_ghost_bound_for_corpse_map(ctx, player_guid, target_map);
    teleport(ctx, player_guid, trigger_id, target_map, [x, y, z, o]);
}

fn teleport(
    ctx: &ReducerContext,
    player_guid: u64,
    trigger_id: u32,
    target_map: u32,
    [x, y, z, o]: [f32; 4],
) {
    if crate::instance::raid_entry_refused(ctx, player_guid, target_map) {
        crate::native::instance::raid_group_required(ctx, player_guid);
        return;
    }
    let instance_id = if crate::instance::is_dungeon_map(target_map) {
        // Admission checks that the Character stands in this trigger, not an inner entrance's.
        if crate::native::instance_shard::enter(
            ctx,
            player_guid,
            trigger_id,
            target_map,
            [x, y, z, o],
        ) {
            return;
        }
        match crate::instance::resolve_or_create_instance(ctx, player_guid, target_map) {
            Ok(id) => id,
            Err(
                refusal @ (crate::instance::EntryRefusal::Full
                | crate::instance::EntryRefusal::TooManyInstances
                | crate::instance::EntryRefusal::InCombat),
            ) => {
                crate::native::instance::abort_entry(ctx, player_guid, target_map, refusal);
                return;
            }
            Err(e) => {
                spacetimedb::log::warn!(
                    "areatrigger {trigger_id}: dungeon entry refused for {player_guid}: {e}"
                );
                crate::native::teleport::area_trigger_refused(ctx, player_guid, target_map);
                return;
            }
        }
    } else {
        0
    };
    if let Err(refusal) =
        crate::world::teleport(ctx, player_guid, target_map, instance_id, [x, y, z, o])
    {
        spacetimedb::log::info!(
            "areatrigger {trigger_id}: teleport refused for {player_guid}: {refusal}"
        );
        crate::native::teleport::area_trigger_refused(ctx, player_guid, target_map);
    }
}

#[cfg(test)]
mod tests {
    use super::{
        requires_trigger_event, scripted_credit, AreaTriggerRoute, AreaTriggerVolume, TriggerCredit,
    };

    #[test]
    fn ghost_portals_follow_only_the_chain_to_the_corpse_map() {
        let parent = |map| match map {
            409 => Some(230),
            469 => Some(229),
            _ => None,
        };
        assert!(super::is_on_the_way_to(230, 409, parent));
        assert!(super::is_on_the_way_to(229, 469, parent));
        assert!(!super::is_on_the_way_to(230, 469, parent));
        assert!(!super::is_on_the_way_to(230, 0, parent));
    }

    #[test]
    fn scripted_events_require_the_matching_incomplete_quest_and_a_living_non_gm() {
        for (trigger, quest) in [(171, 273), (1667, 1265)] {
            assert!(requires_trigger_event(quest));
            let eligible = |entry| entry == quest;
            assert_eq!(
                scripted_credit(trigger, false, || false, eligible),
                Some(TriggerCredit::Event(quest))
            );
            assert_eq!(scripted_credit(trigger, true, || false, eligible), None);
            assert_eq!(scripted_credit(trigger, false, || true, eligible), None);
            assert_eq!(scripted_credit(trigger, false, || false, |_| false), None);
        }
        assert_eq!(scripted_credit(172, false, || false, |_| true), None);
    }

    #[test]
    fn ravenholdt_only_checks_quest_status_and_grants_kill_credit() {
        assert!(!requires_trigger_event(6681));
        for (dead, gm) in [(false, false), (true, false), (false, true)] {
            assert_eq!(
                scripted_credit(3066, dead, || gm, |quest| quest == 6681),
                Some(TriggerCredit::Kill(13936))
            );
            assert_eq!(scripted_credit(3066, dead, || gm, |_| false), None);
        }
    }

    #[test]
    fn areatrigger_sphere_includes_its_three_dimensional_boundary() {
        let route = AreaTriggerRoute {
            source_map: 0,
            source_x: 10.0,
            source_y: 20.0,
            source_z: 30.0,
            target_map: 36,
            target_x: 0.0,
            target_y: 0.0,
            target_z: 0.0,
            target_o: 0.0,
            volume: AreaTriggerVolume {
                radius: 5.0,
                length: 0.0,
                width: 0.0,
                height: 0.0,
                yaw: 0.0,
            },
        };
        assert!(route.contains(13.0, 24.0, 30.0));
        assert!(!route.contains(13.1, 24.0, 30.0));
        assert!(!route.contains(10.0, 20.0, 35.1));
    }

    #[test]
    fn client_areatrigger_sphere_allows_five_yards_of_position_lag() {
        let volume = AreaTriggerVolume {
            radius: 6.0,
            length: 0.0,
            width: 0.0,
            height: 0.0,
            yaw: 0.0,
        };
        let origin = [-14.3628, -393.38, 64.5605];
        let last_position = [-14.5732, -385.475, 62.4561];
        assert!(!volume.contains(origin, last_position));
        assert!(volume.contains_client_position(origin, last_position));
        assert!(volume.contains_client_position([0.0; 3], [11.0, 0.0, 0.0]));
        assert!(!volume.contains_client_position([0.0; 3], [11.1, 0.0, 0.0]));
        assert!(!volume.contains_client_position([0.0; 3], [0.0, 0.0, 11.1]));
        assert!(!volume.contains_client_position([0.0; 3], [f32::NAN, 0.0, 0.0]));
    }

    #[test]
    fn client_areatrigger_box_bounds_position_lag_in_rotated_axes() {
        let volume = AreaTriggerVolume {
            radius: 0.0,
            length: 8.0,
            width: 2.0,
            height: 4.0,
            yaw: std::f32::consts::FRAC_PI_2,
        };
        let origin = [0.0; 3];
        assert!(volume.contains_client_position(origin, [5.9, 8.9, 7.0]));
        assert!(!volume.contains(origin, [5.9, 8.9, 7.0]));
        for outside in [[6.1, 0.0, 0.0], [0.0, 9.1, 0.0], [0.0, 0.0, 7.1]] {
            assert!(!volume.contains_client_position(origin, outside));
        }
    }

    #[test]
    fn finite_trigger_coordinates_cannot_overflow_the_range_gate() {
        let volume = AreaTriggerVolume {
            radius: f32::MAX,
            length: 0.0,
            width: 0.0,
            height: 0.0,
            yaw: 0.0,
        };
        assert!(volume.contains([0.0; 3], [f32::MAX, 0.0, 0.0]));
        assert!(!volume.contains([-f32::MAX, 0.0, 0.0], [f32::MAX, 0.0, 0.0]));
        assert!(!volume.contains([0.0; 3], [f32::NAN, 0.0, 0.0]));
    }

    #[test]
    fn areatrigger_box_applies_yaw_before_its_half_extents() {
        let route = AreaTriggerRoute {
            source_map: 0,
            source_x: 10.0,
            source_y: 20.0,
            source_z: 30.0,
            target_map: 36,
            target_x: 0.0,
            target_y: 0.0,
            target_z: 0.0,
            target_o: 0.0,
            volume: AreaTriggerVolume {
                radius: 0.0,
                length: 8.0,
                width: 2.0,
                height: 4.0,
                yaw: std::f32::consts::FRAC_PI_2,
            },
        };
        assert!(route.contains(10.5, 24.0, 32.0));
        assert!(!route.contains(11.1, 24.0, 30.0));
        assert!(!route.contains(10.0, 20.0, 32.1));
    }

    #[test]
    fn areatrigger_route_refuses_non_finite_coordinates_and_invalid_shapes() {
        let mut route = AreaTriggerRoute {
            source_map: 0,
            source_x: 10.0,
            source_y: 20.0,
            source_z: 30.0,
            target_map: 36,
            target_x: 1.0,
            target_y: 2.0,
            target_z: 3.0,
            target_o: 0.0,
            volume: AreaTriggerVolume {
                radius: 5.0,
                length: 0.0,
                width: 0.0,
                height: 0.0,
                yaw: 0.0,
            },
        };
        assert!(route.valid());
        route.volume.radius = f32::INFINITY;
        assert!(!route.valid());
        route.volume.radius = 0.0;
        assert!(!route.valid());
        route.volume.length = 8.0;
        route.volume.width = 2.0;
        route.volume.height = 4.0;
        assert!(route.valid());
        route.source_x = f32::NAN;
        assert!(!route.valid());
        route.source_x = 10.0;
        route.target_z = f32::INFINITY;
        assert!(!route.valid());
    }
}
