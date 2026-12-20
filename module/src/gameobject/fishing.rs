//! Spell::EffectTransmitted and the fishing branches of GameObject::Update and Use.
use super::*;
use crate::game_fishing_loot;
use crate::skill::skill_line::FISHING;
use lyracore_shared::spatial::{covering_cell_box, grid_cell_id};

const BOBBER: u32 = 35591;
const SECOND: u64 = 1_000_000;

#[table(accessor = game_fishing_channel)]
pub struct FishingChannel {
    #[primary_key]
    pub owner_guid: u64,
    #[unique]
    pub bobber: u64,
    pub spell_id: u32,
    pub expires: u64,
}

crate::outside_table_catalog!(game_fishing_channel);

pub(crate) fn channel(ctx: &ReducerContext, owner: u64) -> Option<FishingChannel> {
    ctx.db.game_fishing_channel().owner_guid().find(owner)
}

pub(crate) fn cancel(ctx: &ReducerContext, owner: u64, spell: u32) -> bool {
    let Some(cast) = channel(ctx, owner).filter(|cast| cast.spell_id == spell) else {
        return false;
    };
    GameObject::delete(ctx, cast.bobber)
}

pub(super) fn finish(ctx: &ReducerContext, guid: u64) {
    let channels = ctx.db.game_fishing_channel();
    if let Some(cast) = channels.bobber().find(guid) {
        channels.owner_guid().delete(cast.owner_guid);
        end_channel(ctx, cast.owner_guid);
    }
}

fn end_channel(ctx: &ReducerContext, owner: u64) {
    crate::native::aura::channel_ended(ctx, owner);
    crate::native::aura::channel_values(ctx, owner, Some(0), 0);
}

// The reference checks whole seconds with a strict > at the start and >= at expiry.
fn deadlines(now: u64, duration_ms: u32, choice: usize) -> (u64, u64) {
    let last = [3, 7, 13, 17][choice];
    let start = now / SECOND + u64::from(duration_ms / 1000).saturating_sub(last);
    ((start + 1) * SECOND, (start + 5) * SECOND)
}

// Spell::EffectTransmitted retries at the surface after a failed swim
// check. Its final test uses the floor elevation, not the depth of water.
fn fishing_surface(z: f32, sample: impl Fn(f32) -> Option<crate::terrain::Liquid>) -> Option<f32> {
    let first = sample(z)?;
    let water = if crate::terrain::swimmable(first.floor, first.level, Some(z)) {
        first
    } else {
        sample(first.level).unwrap_or(first)
    };
    (water.floor.abs() >= 1.0 && water.level > water.floor).then_some(water.level)
}

/// A cast landing outside fishable water completes with no bobber.
pub(crate) fn cast(
    ctx: &ReducerContext,
    caster: &crate::WorldEntity,
    spell: &crate::Spell,
) -> Result<Option<u64>, crate::Refusal> {
    let owner = caster.guid;
    if caster.dead || crate::skill::skill_value(ctx, owner, FISHING, false) == 0 {
        return Err("fishing requires a living angler".into());
    }
    if ctx
        .db
        .game_gameobject_template()
        .entry()
        .find(BOBBER)
        .is_none_or(|row| row.type_id != go_type::FISHING_NODE)
    {
        return Err("missing fishing bobber".into());
    }
    crate::spell::break_channel(ctx, owner);
    let at = crate::world::position(ctx, caster);
    let mut landing = crate::summoning_ritual::transmitted_position(ctx, caster, spell, 0.0, None);
    let map = caster.map_id;
    let Some(z) = fishing_surface(at.z + 1.0, |z| {
        crate::terrain::liquid_at(ctx, map, crate::world::Position { z, ..landing })
    }) else {
        return Ok(None);
    };
    if crate::vmap::los_ray(
        ctx,
        map,
        caster.instance_id,
        [at.x, at.y, at.z + 2.0],
        [landing.x, landing.y, z],
    )
    .is_some()
    {
        return Ok(None);
    }
    landing.z = z;
    let (bite, expires) = deadlines(
        now_micros(ctx),
        spell.duration_ms,
        ctx.random::<usize>() % 4,
    );
    let mut bobber = script::ObjectSummon {
        entry: BOBBER,
        seconds: 0,
        x_bits: 0,
        y_bits: 0,
        z_bits: 0,
        orientation_bits: 0,
    }
    .place_at(ctx, (map, caster.instance_id), landing, owner, [0.0; 4])?;
    bobber.respawn_at_micros = bite;
    let guid = bobber.guid;
    bobber.update(ctx);
    ctx.db.game_fishing_channel().insert(FishingChannel {
        owner_guid: owner,
        bobber: guid,
        spell_id: spell.spell_id,
        expires,
    });
    Ok(Some(guid))
}

pub(super) fn elapsed(ctx: &ReducerContext, object: GameObject, cast: FishingChannel) {
    if now_micros(ctx) >= cast.expires {
        finish(ctx, object.guid);
        crate::native::object::fish_missed(ctx, cast.owner_guid, false);
        GameObject::delete(ctx, object.guid);
        return;
    }
    splash(ctx, object, cast.expires);
}

fn splash(ctx: &ReducerContext, mut object: GameObject, expires: u64) -> GameObject {
    object.state = 1;
    object.respawn_at_micros = expires;
    let object = object.update(ctx);
    crate::native::chat::script_sound(
        ctx,
        object.guid,
        3355,
        crate::creatures::eventai::SoundPlayback::Distance(None),
    );
    crate::native::object::custom_anim(ctx, object.guid, 0);
    object
}

// Signed skill_fishing_base_level from the vmangos World Source 46417908. A missing subzone
// inherits its zone. A missing zone has base zero in ObjectMgr.
fn base_skill(area: u32) -> Option<i32> {
    Some(match area {
        1 | 12 | 14 | 85 | 141 | 215 => -70,
        17 | 38 | 40 | 130 | 148 | 718 | 719 | 1519 | 1537 | 1581 | 1637 | 1638 | 1657 => -20,
        10 | 11 | 44 | 267 | 331 | 406 => 55,
        8 | 15 | 33 | 36 | 45 | 400 | 405 | 796 => 130,
        16 | 28 | 47 | 297 | 357 | 361 | 440 | 490 | 493 | 1417 | 2100 => 205,
        41 | 46 | 139 | 618 | 1112 | 1222 | 1227 | 1377 | 1977 | 2017 | 2057 | 3140 => 330,
        _ => return None,
    })
}

fn caught(skill: i32, base: i32, roll: i32) -> bool {
    skill >= base && skill - base + 5 >= roll
}

fn nearby_hole(
    ctx: &ReducerContext,
    node: &GameObject,
) -> Option<(GameObject, GameObjectTemplate)> {
    // IsWithinDistInMap includes both objects' bounding radii.
    const RADII: f32 = 2.0 * 0.389;
    let mut range = 20.5 + RADII;
    let (x0, x1, y0, y1) = covering_cell_box(node.x, node.y, range);
    let mut nearest = None;
    for x in x0..=x1 {
        for y in y0..=y1 {
            let cell = grid_cell_id(x, y);
            for go in
                ctx.db
                    .game_gameobject()
                    .by_cell()
                    .filter((node.map_id, node.instance_id, cell))
            {
                if go.despawned || go.guid == node.guid {
                    continue;
                }
                let distance =
                    ((node.x - go.x).powi(2) + (node.y - go.y).powi(2) + (node.z - go.z).powi(2))
                        .sqrt();
                if distance >= range {
                    continue;
                }
                let Some(t) = ctx
                    .db
                    .game_gameobject_template()
                    .entry()
                    .find(go.template_entry)
                else {
                    continue;
                };
                if t.is_fishing_hole() && distance < t.data0 as f32 + RADII {
                    range = distance;
                    nearest = Some((go, t));
                }
            }
        }
    }
    nearest
}

pub(super) fn reel(ctx: &ReducerContext, user: &crate::WorldEntity, mut node: GameObject) {
    let owner = user.guid;
    let Some(cast) = channel(ctx, owner).filter(|cast| cast.bobber == node.guid) else {
        return;
    };
    let now = now_micros(ctx);
    if now >= cast.expires {
        elapsed(ctx, node, cast);
        return;
    }
    if node.state == 0 && now >= node.respawn_at_micros {
        node = splash(ctx, node, cast.expires);
    }
    let area = crate::terrain::area_id_at(ctx, node.map_id, node.x, node.y).unwrap_or(0);
    let zone = crate::terrain::zone_id_at(ctx, node.map_id, node.x, node.y).unwrap_or(0);
    let base = base_skill(area).or_else(|| base_skill(zone)).unwrap_or(0);
    let skill = crate::skill::skill_value(ctx, owner, FISHING, false) as i32;
    if node.state == 0 || !caught(skill, base, 1 + (ctx.random::<u32>() % 100) as i32) {
        crate::native::object::fish_missed(ctx, owner, node.state != 0);
        GameObject::delete(ctx, node.guid);
        return;
    }
    crate::skill::gain_profession_skill(ctx, owner, FISHING, 1, 0);
    // GameObject::Use detaches the bobber before SendLoot. Deleting the
    // node must not finish the channel until its viewers see it disappear.
    ctx.db.game_fishing_channel().owner_guid().delete(owner);
    if let Some((hole, template)) = nearby_hole(ctx, &node) {
        open_hole(ctx, owner, hole, &template);
        crate::native::object::despawn_anim(ctx, node.guid);
        GameObject::delete(ctx, node.guid);
        end_channel(ctx, owner);
        return;
    }
    let at = crate::world::position(ctx, user);
    let rows = |id: u32| {
        ctx.db
            .game_fishing_loot()
            .by_zone()
            .filter(id)
            .map(crate::loot::LootRow::from)
            .collect::<Vec<_>>()
    };
    let mut drops = rows(area);
    if drops.is_empty() && zone != area {
        drops = rows(zone);
    }
    if area == 11 && (at.x + 4074.74).powi(2) + (at.y + 1315.79).powi(2) < 100.0 * 100.0 {
        drops.clear();
    }
    node.respawn_at_micros = 0;
    let guid = node.guid;
    node.update(ctx);
    open(ctx, owner, guid, drops);
    end_channel(ctx, owner);
}

// A partial release leaves GO_ACTIVATED and its existing roll intact.
// Reaping the roll on full release also clears its opener records.
pub(super) fn hole_activated(ctx: &ReducerContext, guid: u64) -> bool {
    ctx.db
        .game_corpse_loot_eligible()
        .by_corpse()
        .filter(guid)
        .next()
        .is_some()
}

pub(super) fn open_hole(
    ctx: &ReducerContext,
    owner: u64,
    hole: GameObject,
    template: &GameObjectTemplate,
) {
    if loot_window_open(ctx, hole.guid) {
        return;
    }
    if hole_activated(ctx, hole.guid) {
        show(ctx, owner, hole.guid);
        return;
    }
    let rows = ctx
        .db
        .game_gameobject_loot()
        .by_loot()
        .filter(template.data1)
        .map(crate::loot::LootRow::from)
        .collect();
    open(ctx, owner, hole.guid, rows);
}

fn open(ctx: &ReducerContext, owner: u64, guid: u64, rows: Vec<crate::loot::LootRow>) {
    let mut conditions = crate::loot::LootConditions::new(
        ctx,
        Some(crate::condition::Party::Object(guid)),
        &[owner],
    );
    let winners = crate::loot::roll_loot_rows(ctx, guid, rows, &mut conditions);
    crate::loot::insert_corpse_rows(
        ctx,
        guid,
        winners,
        &[owner],
        crate::loot::UnneededQuestDrop::Drop,
        &mut conditions,
    );
    show(ctx, owner, guid);
}

fn show(ctx: &ReducerContext, owner: u64, guid: u64) {
    record_chest_opener(ctx, guid, owner);
    if !crate::native::loot::show_fishing(ctx, owner, guid) {
        chest_loot_released(ctx, owner, guid);
    }
}

// HandleAutostoreLootItemOpcode exempts owned bobbers and fishing holes from range.
pub(crate) fn remote_loot(ctx: &ReducerContext, owner: u64, guid: u64) -> bool {
    crate::native::loot::open_source(ctx, owner) == Some(guid)
        && ctx
            .db
            .game_gameobject()
            .guid()
            .find(guid)
            .and_then(|go| {
                ctx.db
                    .game_gameobject_template()
                    .entry()
                    .find(go.template_entry)
            })
            .is_some_and(|t| {
                t.is_fishing_hole()
                    || (t.type_id == go_type::FISHING_NODE && script::creator(ctx, guid) == owner)
            })
}

pub(super) fn release_hole(
    ctx: &ReducerContext,
    object: GameObject,
    template: &GameObjectTemplate,
) {
    crate::loot::reap_corpse_loot_family(ctx, object.guid);
    let data = ctx.db.game_gameobject_query().entry().find(template.entry);
    let words = data.as_ref().map_or(&[][..], |row| row.data.as_slice());
    let limit = hole_limit(words, ctx.random());
    if spend_use(ctx, object.guid, limit) {
        ctx.db.game_gameobject_uses().guid().delete(object.guid);
        despawn_chest(ctx, object, template);
    }
}

// DoLootRelease draws a fresh inclusive limit only after the hole is looted.
fn hole_limit(words: &[i32], draw: u32) -> u32 {
    let word = |i: usize| words.get(i).copied().unwrap_or(0).max(1) as u32;
    let min = word(2);
    let max = word(3).max(min);
    min + draw % (max - min + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fishing_rechecks_the_surface_and_compares_the_supporting_floor_to_zero() {
        let water = |level, floor| {
            Some(crate::terrain::Liquid {
                level,
                floor,
                deep: false,
                magma: false,
            })
        };
        assert_eq!(fishing_surface(0.0, |_| water(5.0, -0.5)), None);
        assert_eq!(fishing_surface(0.0, |_| water(5.0, -1.0)), Some(5.0));
        assert_eq!(fishing_surface(5.0, |_| water(5.0, 4.5)), Some(5.0));
        assert_eq!(
            fishing_surface(9.0, |z| if z == 9.0 {
                water(5.0, 4.0)
            } else {
                assert_eq!(z, 5.0);
                water(5.0, 0.0)
            }),
            None
        );
        assert_eq!(fishing_surface(0.0, |_| None), None);
    }

    #[test]
    fn bite_starts_after_the_strict_second_boundary_and_ends_at_expiry() {
        for (i, bite) in [28, 24, 18, 14].into_iter().enumerate() {
            assert_eq!(
                deadlines(500_000, 30_000, i),
                (bite * SECOND, (bite + 4) * SECOND)
            );
        }
    }

    #[test]
    fn fishing_hole_uses_both_endpoints_and_handles_an_unset_maximum() {
        let pool = [4, 17440, 2, 6];
        assert_eq!(hole_limit(&pool, 0), 2);
        assert_eq!(hole_limit(&pool, 4), 6);
        assert_eq!(hole_limit(&[3, 1415, 10, 0], 42), 10);
    }

    #[test]
    fn effective_skill_must_meet_the_floor_before_the_five_percent_roll() {
        assert!(!caught(204, 205, 1));
        assert!(caught(205, 205, 5));
        assert!(!caught(205, 205, 6));
        assert!(caught(300, 205, 100));
        assert!(caught(1, base_skill(12).unwrap(), 76));
        assert_eq!(base_skill(3140), Some(330));
        assert_eq!(base_skill(796), Some(130));
        assert_eq!(base_skill(1497), None);
        assert_eq!(base_skill(0), None);
    }
}
