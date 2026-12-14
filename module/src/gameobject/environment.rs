//! GameObject::Update, GO_READY. Search from players so idle maps cost no trap scans.
use super::*;
use lyracore_shared::spatial::{covering_cell_box, grid_cell_id};

// Largest positive data2 among placed, spell-bearing environmental traps in patch 10.
const MAX_RADIUS: i32 = 20;
const OBJECT_RADIUS: f32 = 0.388_888_9;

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
        // Other named traps have their own proximity rules.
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

pub(super) fn advance(ctx: &ReducerContext) -> usize {
    let mut visited = HashSet::new();
    let now_secs = crate::time::now_secs(ctx);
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
                        || script::is_summon(object.guid)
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
                        || ctx
                            .db
                            .game_gameobject_trap_cooldown()
                            .go_guid()
                            .find(object.guid)
                            .is_some_and(|timer| {
                                cooling_down(timer.ready_at.to_micros_since_unix_epoch(), now_secs)
                            })
                    {
                        continue;
                    }
                    // PlayerSearcher selects a player before AI::OnUse can veto the cast.
                    visited.insert(object.guid);
                    if alterac_mine(entry) {
                        trigger_mine(ctx, &player, object, data.faction, trap.spell_id);
                    } else {
                        if !allowed(ctx, &player, entry, true) {
                            continue;
                        }
                        start_trap_cooldown(ctx, &object, trap_cooldown_secs(trap.cooldown_secs));
                        let deactivated = cast_object_spell(
                            ctx,
                            &player,
                            object.guid,
                            [object.x, object.y, object.z],
                            trap.spell_id,
                        );
                        let charges = data.data.get(4).copied().unwrap_or(0).max(0) as u32;
                        if !deactivated && spend_use(ctx, object.guid, charges) {
                            deactivate_from_script(ctx, object, 0);
                        }
                    }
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
        assert!(!admits("go_av_landmine", true, |_| unreachable!()));
        assert!(admits("", true, |_| unreachable!()));
        assert!(!admits("go_transpolyporter", false, |_| false));
        assert!(!admits("go_arathi_cannon_fire", false, |_| unreachable!()));
    }
}
