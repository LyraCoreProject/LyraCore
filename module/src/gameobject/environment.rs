//! GameObject::Update, GO_READY. Search from players so idle maps cost no trap scans.
use super::*;
use lyracore_shared::spatial::{covering_cell_box, grid_cell_id};

// Largest positive data2 among placed, spell-bearing environmental traps in patch 10.
const MAX_RADIUS: i32 = 20;
const OBJECT_RADIUS: f32 = 0.388_888_9;

// Wild summons carry no creator. The player entering the light is the caster
// of both the blessing and the quest credit spell.
fn environmental(entry: u32, summoned: bool) -> bool {
    !summoned || matches!(entry, 180876 | 180877)
}

fn in_range(delta: [f32; 3], radius: i32, padding: f32) -> bool {
    radius > 0 && delta.iter().map(|d| d * d).sum::<f32>() < (radius as f32 + padding).powi(2)
}

// GO_READY skips the entire cooldown second (time_t comparison >=).
// Direct GameObject::Use instead permits activation at the deadline.
fn cooling_down(ready_micros: i64, now_secs: u64) -> bool {
    ready_micros.max(0) as u64 / 1_000_000 >= now_secs
}

fn admits(name: &str, proximity: bool, carries: impl FnOnce(u32) -> bool) -> bool {
    match name {
        "go_arathi_cannon_fire" => false,
        "" => true,
        "go_transpolyporter" => carries(9173),
        // Named traps with special targeting are handled before this check.
        _ => !proximity,
    }
}

pub(super) fn alterac_mine(entry: u32) -> bool {
    matches!(entry, 179324 | 179325)
}

// go_av_landmineAI::OnUse vetoes a friendly activation before spending the object.
fn mine_on_use(hostile: bool, despawn: impl FnOnce(), cast: impl FnOnce()) {
    if hostile {
        despawn();
        cast();
    }
}

pub(super) fn trigger_mine(
    ctx: &ReducerContext,
    user: &crate::WorldEntity,
    object: GameObject,
    faction: u32,
    spell: u32,
) {
    let guid = object.guid;
    let origin = [object.x, object.y, object.z];
    mine_on_use(
        crate::faction::is_hostile(ctx, faction, user.faction_template),
        || deactivate_from_script(ctx, object, 0),
        || {
            cast_object_spell(ctx, user, guid, origin, spell);
        },
    );
}

pub(super) fn allowed(
    ctx: &ReducerContext,
    user: &crate::WorldEntity,
    entry: u32,
    proximity: bool,
) -> bool {
    let settings = ctx.db.game_gameobject_script_start().entry().find(entry);
    admits(
        settings.as_ref().map_or("", |s| s.script_name.as_str()),
        proximity,
        |item| user.is_player() && crate::items::item_count(ctx, user.guid, item) > 0,
    )
}

fn owned_radius(entry: u32, radius: i32, charges: u32) -> Option<f32> {
    if charges == 0 || radius <= 0 {
        return None;
    }
    Some(match entry {
        2561 | 164638 | 164639 | 164839 | 164872..=164877 | 164879 | 164880 => 2.5,
        _ => radius as f32,
    })
}

fn ready(ctx: &ReducerContext, guid: u64, now_secs: u64) -> bool {
    !ctx.db
        .game_gameobject_trap_cooldown()
        .go_guid()
        .find(guid)
        .is_some_and(|timer| cooling_down(timer.ready_at.to_micros_since_unix_epoch(), now_secs))
}

fn mine_veto(name: &str, hostile: impl FnOnce() -> bool) -> Option<bool> {
    (name == "go_av_landmine").then(|| !hostile())
}

fn activate(
    ctx: &ReducerContext,
    object: GameObject,
    trap: &GameObjectTrap,
    data: &GameObjectQuery,
    owner: Option<&crate::WorldEntity>,
    target: &crate::WorldEntity,
) {
    if alterac_mine(object.template_entry) && owner.is_none() {
        trigger_mine(ctx, target, object, data.faction, trap.spell_id);
        return;
    }
    let settings = ctx
        .db
        .game_gameobject_script_start()
        .entry()
        .find(object.template_entry);
    let name = settings.as_ref().map_or("", |s| s.script_name.as_str());
    let mine = mine_veto(name, || match owner {
        Some(unit) => crate::combat::is_hostile_target(ctx, unit, target),
        None => crate::reputation::trap_is_hostile(ctx, data.faction, target),
    });
    if mine.unwrap_or_else(|| {
        !admits(name, true, |item| {
            target.is_player() && crate::items::item_count(ctx, target.guid, item) > 0
        })
    }) {
        return;
    }
    start_trap_cooldown(ctx, &object, trap_cooldown_secs(trap.cooldown_secs));
    if let Some(owner) = owner {
        crate::hunter_trap::spring(ctx, owner, &object, target.guid);
    } else if object.map_id == 249 && object.template_entry == 176511 && trap.spell_id == 17647 {
        crate::spell::cast::object::hatch(ctx, &object, target.guid);
    } else if cast_object_spell(
        ctx,
        target,
        object.guid,
        [object.x, object.y, object.z],
        trap.spell_id,
    ) {
        return;
    }
    let charges = data.data.get(4).copied().unwrap_or(0).max(0) as u32;
    if mine.is_some() || spend_use(ctx, object.guid, charges) {
        deactivate_from_script(ctx, object, 0);
    }
}

// A charged summon can spring on an NPC even when no player is nearby.
fn owned_traps(ctx: &ReducerContext, now_secs: u64, visited: &mut HashSet<u64>) {
    use super::script::game_script_object;
    for row in ctx.db.game_script_object().iter() {
        if row.owner_guid == 0 || is_gameobject_guid(row.owner_guid) {
            continue;
        }
        let Some(object) = ctx
            .db
            .game_gameobject()
            .guid()
            .find(row.guid)
            .filter(|o| !o.despawned)
        else {
            continue;
        };
        let entry = object.template_entry;
        let Some(trap) = ctx
            .db
            .game_gameobject_trap()
            .entry()
            .find(entry)
            .filter(|t| t.spell_id != 0)
        else {
            continue;
        };
        let Some(data) = ctx.db.game_gameobject_query().entry().find(entry) else {
            continue;
        };
        let Some(radius) = owned_radius(
            entry,
            data.data.get(2).copied().unwrap_or(0),
            data.data.get(4).copied().unwrap_or(0).max(0) as u32,
        ) else {
            continue;
        };
        let Some(owner) = ctx
            .db
            .game_world_entity()
            .guid()
            .find(row.owner_guid)
            .filter(|u| crate::helpers::in_same_partition(u, object.map_id, object.instance_id))
        else {
            continue;
        };
        visited.insert(object.guid);
        if ready(ctx, object.guid, now_secs) {
            if let Some(target) =
                crate::hunter_trap::nearest_enemy(ctx, &owner, &object, radius, false)
            {
                activate(ctx, object, &trap, &data, Some(&owner), &target);
            }
        }
    }
}

pub(super) fn advance(ctx: &ReducerContext) -> usize {
    crate::creatures::dire_maul_reactions::fixed_traps(ctx);
    let mut visited = HashSet::new();
    let now_secs = crate::time::now_secs(ctx);
    owned_traps(ctx, now_secs, &mut visited);
    for session in ctx.db.game_native_player().iter() {
        let guid = session.character_guid;
        let Ok(player) = crate::helpers::live_entity(ctx, guid) else {
            continue;
        };
        if player.dead || session.teleport.is_some() {
            continue;
        }
        // go_sapphiron_birth: an 80-yard trap without a spell, beyond MAX_RADIUS.
        crate::encounter::dungeons::naxxramas::frostwyrm_lair::approach(ctx, &player);
        let at = crate::world::position(ctx, &player);
        let padding = OBJECT_RADIUS + crate::combat::reach::bounding_radius(ctx, &player);
        let (x0, x1, y0, y1) = covering_cell_box(at.x, at.y, MAX_RADIUS as f32 + padding);
        'cells: for x in x0..=x1 {
            for y in y0..=y1 {
                let cell = (player.map_id, player.instance_id, grid_cell_id(x, y));
                for object in ctx.db.game_gameobject().by_cell().filter(cell) {
                    if object.despawned
                        || !environmental(object.template_entry, script::is_summon(object.guid))
                        || banded_local_id(HUNTER_TRAP_BAND, object.guid).is_some()
                        || visited.contains(&object.guid)
                    {
                        continue;
                    }
                    let delta = [at.x - object.x, at.y - object.y, at.z - object.z];
                    if !in_range(delta, MAX_RADIUS, padding) {
                        continue;
                    }
                    let entry = object.template_entry;
                    let Some(trap) = ctx.db.game_gameobject_trap().entry().find(entry) else {
                        continue;
                    };
                    let Some(data) = ctx.db.game_gameobject_query().entry().find(entry) else {
                        continue;
                    };
                    if trap.spell_id == 0
                        || !in_range(delta, data.data.get(2).copied().unwrap_or(0), padding)
                        || !ready(ctx, object.guid, now_secs)
                    {
                        continue;
                    }
                    // PlayerSearcher selects a player before AI::OnUse can veto the cast.
                    visited.insert(object.guid);
                    let creator = script::creator(ctx, object.guid);
                    let owner = (creator != 0)
                        .then(|| ctx.db.game_world_entity().guid().find(creator))
                        .flatten()
                        .filter(|u| {
                            crate::helpers::in_same_partition(u, object.map_id, object.instance_id)
                        });
                    activate(ctx, object, &trap, &data, owner.as_ref(), &player);
                    // A teleport or lethal spell invalidates the original search position.
                    if crate::native::is_world_porting(ctx, guid)
                        || crate::helpers::live_entity(ctx, guid)
                            .ok()
                            .is_none_or(|unit| {
                                unit.dead
                                    || unit.map_id != player.map_id
                                    || unit.instance_id != player.instance_id
                                    || crate::world::position(ctx, &unit).dist_sq(&at) > 0.0
                            })
                    {
                        break 'cells;
                    }
                }
            }
        }
    }
    visited.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alterac_mines_ignore_friends_and_despawn_before_casting_on_enemies() {
        assert!(alterac_mine(179324) && alterac_mine(179325));
        assert!(!alterac_mine(179326));
        mine_on_use(
            false,
            || panic!("friendly despawn"),
            || panic!("friendly cast"),
        );
        let step = std::cell::Cell::new(0);
        mine_on_use(true, || step.set(1), || assert_eq!(step.replace(2), 1));
        assert_eq!(step.get(), 2);
    }

    #[test]
    fn charged_summons_search_units_and_only_hostile_players_spring_mines() {
        assert_eq!(owned_radius(164638, 3, 1), Some(2.5));
        assert_eq!(owned_radius(179324, 4, 1), Some(4.0));
        assert_eq!(owned_radius(179325, 4, 0), None);
        assert_eq!(mine_veto("go_av_landmine", || false), Some(true));
        assert_eq!(mine_veto("go_av_landmine", || true), Some(false));
        assert_eq!(mine_veto("", || unreachable!()), None);
    }
    #[test]
    fn moonlight_traps_use_player_proximity_while_other_script_summons_stay_excluded() {
        assert!(environmental(180876, true));
        assert!(environmental(180877, true));
        assert!(!environmental(36727, true));
        assert!(environmental(36727, false));
    }

    #[test]
    fn proximity_waits_until_the_second_after_the_cooldown() {
        assert!(cooling_down(3_000_000, 3));
        assert!(cooling_down(3_999_999, 3));
        assert!(!cooling_down(3_999_999, 4));
    }

    #[test]
    fn environmental_traps_check_height_and_skip_zero_radius_links() {
        assert!(in_range([0., 0., 2.5], 2, 0.75));
        assert!(!in_range([0., 0., 2.75], 2, 0.75));
        assert!(!in_range([0., 0., 0.], 0, 0.75));
        assert!(!in_range([2., 2., 0.], 2, 0.75));
    }

    #[test]
    fn transpolyporters_require_the_item_and_arathi_cannon_fire_is_disabled() {
        assert!(admits("go_transpolyporter", true, |item| item == 9173));
        assert!(!admits("go_transpolyporter", true, |_| false));
        assert!(!admits("go_arathi_cannon_fire", true, |_| unreachable!()));

        assert!(admits("", true, |_| unreachable!()));
        assert!(!admits("go_transpolyporter", false, |_| false));
        assert!(!admits("go_arathi_cannon_fire", false, |_| unreachable!()));
    }
}
