use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use crate::gameobject::{game_gameobject, game_gameobject_template, GameObject};
use crate::go_model::game_go_model;
use lyracore_shared::constants::go_type;
use lyracore_shared::spatial::{cell_id_at, grid_cell, grid_cell_id};
use lyracore_shared::vmap::{decode, segment_tri_hit, supports_walking};
use spacetimedb::{reducer, table, ReducerContext, Table};

// Keep oversized models and pre-migration rows in cell zero, checked by every ray.
const LOCAL_RADIUS: f32 = 8.0;

#[table(
    accessor = game_go_collider,
    index(accessor = by_partition, btree(columns = [map_id, instance_id])),
    index(accessor = by_cell, btree(columns = [map_id, instance_id, cell]))
)]
#[derive(Clone, Debug, PartialEq)]
pub struct GoCollider {
    #[primary_key]
    pub go_guid: u64,
    pub map_id: u32,
    pub instance_id: u64,
    pub entry: u32,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub radius_world: f32,
    #[default(0i64)]
    pub cell: i64,
}

type Cells = BTreeMap<i64, Vec<GoCollider>>;
type Partition = (u32, u64);

thread_local! {
    static PLACING: RefCell<Option<BTreeMap<Partition, Rc<Cells>>>> = const { RefCell::new(None) };
}

/// Placement rays share a map’s colliders. Door and chest state can change between rays.
pub(crate) fn placing() -> impl Drop {
    struct Scope(bool);
    impl Drop for Scope {
        fn drop(&mut self) {
            if self.0 {
                PLACING.take();
            }
        }
    }
    PLACING.with_borrow_mut(|held| {
        let first = held.is_none();
        held.get_or_insert_with(BTreeMap::new);
        Scope(first)
    })
}

fn changed() {
    PLACING.with_borrow_mut(|held| {
        if let Some(held) = held {
            held.clear();
        }
    });
}

fn placement_cells(ctx: &ReducerContext, partition: Partition) -> Option<Rc<Cells>> {
    PLACING.with_borrow_mut(|held| {
        let cells = held.as_mut()?.entry(partition).or_insert_with(|| {
            let mut cells = Cells::new();
            // Use the same index as an individual ray so each cell keeps its visit order.
            for row in ctx.db.game_go_collider().by_cell().filter(partition) {
                cells.entry(row.cell).or_default().push(row);
            }
            Rc::new(cells)
        });
        Some(cells.clone())
    })
}

pub(crate) fn register(ctx: &ReducerContext, go: &GameObject) {
    remove(ctx, go.guid);
    if go.despawned {
        return;
    }
    let Some(template) = ctx
        .db
        .game_gameobject_template()
        .entry()
        .find(go.template_entry)
    else {
        return;
    };
    if !matches!(
        crate::gameobject::client_type(template.type_id, template.gather_skill_line),
        go_type::DOOR | go_type::BUTTON | go_type::CHEST | go_type::GOOBER
    ) {
        return;
    }
    let Some(model) = ctx.db.game_go_model().entry().find(go.template_entry) else {
        return;
    };
    let tris = match decode(&model.blob) {
        Ok(tris) => tris,
        Err(err) => {
            spacetimedb::log::error!("GameObject model {} does not decode: {err:?}", model.entry);
            return;
        }
    };
    let radius_world = origin_radius(&tris, model.scale);
    if !radius_world.is_finite()
        || model.scale <= 0.0
        || radius_world < 0.0
        || ![go.x, go.y, go.z].iter().all(|v| v.is_finite())
    {
        return;
    }
    changed();
    ctx.db.game_go_collider().insert(GoCollider {
        go_guid: go.guid,
        map_id: go.map_id,
        instance_id: go.instance_id,
        entry: go.template_entry,
        x: go.x,
        y: go.y,
        z: go.z,
        radius_world,
        cell: if radius_world <= LOCAL_RADIUS {
            cell_id_at(go.x, go.y)
        } else {
            0
        },
    });
}

pub(crate) fn remove(ctx: &ReducerContext, guid: u64) {
    if ctx.db.game_go_collider().go_guid().delete(guid) {
        changed();
    }
}

#[reducer]
pub fn rebuild_go_colliders(ctx: &ReducerContext) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let guids: Vec<_> = ctx
        .db
        .game_go_collider()
        .iter()
        .map(|c| c.go_guid)
        .collect();
    for guid in guids {
        remove(ctx, guid);
    }
    for go in ctx.db.game_gameobject().iter() {
        register(ctx, &go);
    }
    Ok(())
}

// The broad phase uses the placement origin. The imported box-centred
// radius can discard a hit when the whole mesh is offset from that origin.
fn origin_radius(tris: &[lyracore_shared::vmap::VmapTri], scale: f32) -> f32 {
    tris.iter()
        .flat_map(|t| t.verts)
        .map(|v| dot(v, v))
        .fold(0.0_f32, f32::max)
        .sqrt()
        * scale
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}
fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|i| a[i] - b[i])
}
fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn overlaps_sphere(a: [f32; 3], b: [f32; 3], center: [f32; 3], radius: f32) -> bool {
    let dir = sub(b, a);
    let len_sq = dot(dir, dir);
    let t = if len_sq > 0.0 {
        (dot(sub(center, a), dir) / len_sq).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let nearest = std::array::from_fn(|i| a[i] + t * dir[i]);
    let offset = sub(nearest, center);
    dot(offset, offset) <= radius * radius + 0.0001
}

pub(crate) fn local_point(
    point: [f32; 3],
    position: [f32; 3],
    rotation: [f32; 4],
    yaw: f32,
    scale: f32,
) -> Option<[f32; 3]> {
    if !scale.is_finite() || scale <= 0.0 {
        return None;
    }
    let q = if rotation == [0.0; 4] {
        [0.0, 0.0, (yaw * 0.5).sin(), (yaw * 0.5).cos()]
    } else {
        rotation
    };
    let norm = q.iter().map(|v| v * v).sum::<f32>().sqrt();
    if !norm.is_finite() || norm == 0.0 {
        return None;
    }
    let v = sub(point, position);
    let axis = [-q[0] / norm, -q[1] / norm, -q[2] / norm];
    let uv = cross(axis, v);
    let uuv = cross(axis, uv);
    let local = std::array::from_fn(|i| (v[i] + 2.0 * (q[3] / norm * uv[i] + uuv[i])) / scale);
    local.iter().all(|v| v.is_finite()).then_some(local)
}

pub(crate) fn ray(
    ctx: &ReducerContext,
    map_id: u32,
    instance_id: u64,
    a: [f32; 3],
    b: [f32; 3],
) -> Option<[f32; 3]> {
    cast(ctx, map_id, instance_id, a, b, false)
}

pub(crate) fn floor_ray(
    ctx: &ReducerContext,
    map_id: u32,
    instance_id: u64,
    a: [f32; 3],
    b: [f32; 3],
) -> Option<[f32; 3]> {
    cast(ctx, map_id, instance_id, a, b, true)
}

// Limit index probes on long diagonal rays. A long ray can scan the partition instead.
fn ray_cells(a: [f32; 3], b: [f32; 3]) -> Option<impl Iterator<Item = i64>> {
    let (x0, y0) = grid_cell(a[0].max(b[0]) + LOCAL_RADIUS, a[1].max(b[1]) + LOCAL_RADIUS);
    let (x1, y1) = grid_cell(a[0].min(b[0]) - LOCAL_RADIUS, a[1].min(b[1]) - LOCAL_RADIUS);
    if x0
        .abs_diff(x1)
        .saturating_add(1)
        .saturating_mul(y0.abs_diff(y1).saturating_add(1))
        > 64
    {
        return None;
    }
    let cells = (x0..=x1).flat_map(move |x| (y0..=y1).map(move |y| grid_cell_id(x, y)));
    Some(std::iter::once(0).chain(cells.filter(|&cell| cell != 0)))
}

fn cast(
    ctx: &ReducerContext,
    map_id: u32,
    instance_id: u64,
    a: [f32; 3],
    b: [f32; 3],
    floor_only: bool,
) -> Option<[f32; 3]> {
    let mut nearest: Option<f32> = None;
    let cells = ray_cells(a, b);
    let colliders = ctx.db.game_go_collider();
    let wide = cells
        .is_none()
        .then(|| colliders.by_partition().filter((map_id, instance_id)));
    let held = cells
        .as_ref()
        .and_then(|_| placement_cells(ctx, (map_id, instance_id)));
    let local = cells.into_iter().flatten().flat_map(|cell| {
        let read = || colliders.by_cell().filter((map_id, instance_id, cell));
        let cached = held
            .as_ref()
            .and_then(|rows| rows.get(&cell))
            .into_iter()
            .flatten()
            .cloned();
        if held.is_some() {
            crate::pass::audit(
                "placement colliders",
                || cached.clone().collect::<Vec<_>>(),
                || read().collect(),
            );
        }
        cached.chain(held.is_none().then(read).into_iter().flatten())
    });
    for collider in local.chain(wide.into_iter().flatten()) {
        if !overlaps_sphere(
            a,
            b,
            [collider.x, collider.y, collider.z],
            collider.radius_world,
        ) {
            continue;
        }
        let Some(go) = ctx.db.game_gameobject().guid().find(collider.go_guid) else {
            continue;
        };
        if go.despawned {
            continue;
        }
        // A script can change the lid independently of the loot state,
        // even without a deadline. Only chests need the loot lookups.
        let Some(template) = ctx
            .db
            .game_gameobject_template()
            .entry()
            .find(go.template_entry)
        else {
            continue;
        };
        let kind = crate::gameobject::client_type(template.type_id, template.gather_skill_line);
        let ready = if kind == go_type::CHEST {
            crate::gameobject::opened_phase(ctx, &go) == crate::gameobject::ChestPhase::Ready
        } else {
            crate::native::object::visible_state(
                go.state,
                kind,
                template.data1,
                go.respawn_at_micros != 0,
            ) == 1
        };
        if !ready {
            continue;
        }
        let Some(model) = ctx.db.game_go_model().entry().find(collider.entry) else {
            continue;
        };
        let pos = [go.x, go.y, go.z];
        let rotation = [go.rotation_0, go.rotation_1, go.rotation_2, go.rotation_3];
        let Some(local_a) = local_point(a, pos, rotation, go.orientation, model.scale) else {
            continue;
        };
        let Some(local_b) = local_point(b, pos, rotation, go.orientation, model.scale) else {
            continue;
        };
        let tris = match decode(&model.blob) {
            Ok(tris) => tris,
            Err(err) => {
                spacetimedb::log::error!(
                    "GameObject model {} does not decode: {err:?}",
                    model.entry
                );
                continue;
            }
        };
        let local_up = sub(local_a, local_b);
        for tri in tris {
            if floor_only
                && !supports_walking(
                    cross(
                        sub(tri.verts[1], tri.verts[0]),
                        sub(tri.verts[2], tri.verts[0]),
                    ),
                    local_up,
                )
            {
                continue;
            }
            if let Some(t) = segment_tri_hit(local_a, local_b, tri.verts) {
                nearest = Some(nearest.map_or(t, |old| old.min(t)));
            }
        }
    }
    nearest.map(|t| std::array::from_fn(|i| a[i] + t * (b[i] - a[i])))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_rays_include_overlapping_cells_and_the_oversized_model_bucket() {
        let cells: Vec<_> = ray_cells([-1.0, 1.0, 0.0], [1.0, 1.0, 0.0])
            .unwrap()
            .collect();
        assert_eq!(cells.iter().filter(|&&cell| cell == 0).count(), 1);
        for (x, y) in [(-8.0, -5.0), (8.0, 5.0), (1.0, -6.0)] {
            assert!(cells.contains(&cell_id_at(x, y)));
        }
        assert!(!cells.contains(&cell_id_at(600.0, 10.0)));
        assert!(ray_cells([0.0; 3], [500.0; 3]).is_none());
    }

    #[test]
    fn sphere_rejects_only_segments_outside_the_bound() {
        assert!(overlaps_sphere(
            [-2.0, 1.0, 0.0],
            [2.0, 1.0, 0.0],
            [0.0; 3],
            1.0
        ));
        assert!(overlaps_sphere([0.0; 3], [0.0; 3], [0.0; 3], 1.0));
        assert!(!overlaps_sphere([2.0; 3], [2.0; 3], [0.0; 3], 1.0));
        assert!(!overlaps_sphere(
            [-2.0, 2.0, 0.0],
            [2.0, 2.0, 0.0],
            [0.0; 3],
            1.0
        ));
        assert!(!overlaps_sphere(
            [2.0, 0.0, 0.0],
            [3.0, 0.0, 0.0],
            [0.0; 3],
            1.0
        ));
    }

    fn near(actual: [f32; 3], expected: [f32; 3]) {
        for i in 0..3 {
            assert!(
                (actual[i] - expected[i]).abs() < 0.0001,
                "{actual:?} != {expected:?}"
            );
        }
    }

    #[test]
    fn local_transform_undoes_translation_yaw_and_scale() {
        near(
            local_point(
                [10.0, 24.0, 36.0],
                [10.0, 20.0, 30.0],
                [0.0; 4],
                std::f32::consts::FRAC_PI_2,
                2.0,
            )
            .unwrap(),
            [2.0, 0.0, 3.0],
        );
    }

    #[test]
    fn stored_quaternion_overrides_yaw_and_rotates_out_of_the_horizontal_plane() {
        let q = [1.0, 0.0, 0.0, 1.0];
        near(
            local_point([2.0, -6.0, 4.0], [0.0; 3], q, 2.0, 2.0).unwrap(),
            [1.0, 2.0, 3.0],
        );
    }

    #[test]
    fn transformed_segment_preserves_the_world_hit_parameter() {
        let pos = [10.0, 20.0, 30.0];
        let a = local_point(
            [10.0, 16.0, 30.0],
            pos,
            [0.0; 4],
            std::f32::consts::FRAC_PI_2,
            2.0,
        )
        .unwrap();
        let b = local_point(
            [10.0, 24.0, 30.0],
            pos,
            [0.0; 4],
            std::f32::consts::FRAC_PI_2,
            2.0,
        )
        .unwrap();
        let tri = [[0.0, -1.0, -1.0], [0.0, 1.0, -1.0], [0.0, 0.0, 1.0]];
        assert!((segment_tri_hit(a, b, tri).unwrap() - 0.5).abs() < 0.0001);
    }

    #[test]
    fn an_off_centre_face_survives_scaled_yaw_and_the_origin_bound() {
        // This wall sits four local yards off the origin. Its box radius
        // alone would discard the ray before the narrow phase sees it.
        let wall = [[4., -1., 0.], [4., 0., 2.], [4., 1., 0.]];
        let origin = [10., 20., 30.];
        let a = [10., 27., 32.];
        let b = [10., 29., 32.];
        let scale = 2.;
        use lyracore_shared::vmap::{TriClass, VmapTri};
        let radius = origin_radius(
            &[VmapTri {
                verts: wall,
                class: TriClass::M2,
            }],
            scale,
        );
        assert!(!overlaps_sphere(a, b, origin, 2f32.sqrt() * scale));
        assert!(overlaps_sphere(a, b, origin, radius));
        let local =
            |p| local_point(p, origin, [0.; 4], std::f32::consts::FRAC_PI_2, scale).unwrap();
        assert!((segment_tri_hit(local(a), local(b), wall).unwrap() - 0.5).abs() < 0.0001);
    }

    #[test]
    fn invalid_transforms_do_not_produce_hits() {
        for scale in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            assert!(local_point([0.0; 3], [0.0; 3], [0.0; 4], 0.0, scale).is_none());
        }
        assert!(local_point([0.0; 3], [0.0; 3], [f32::NAN; 4], 0.0, 1.0).is_none());
    }

    #[test]
    fn walking_support_uses_world_slope_after_model_rotation_and_scale() {
        let local_floor = [[-1.0, -1.0, 0.0], [1.0, -1.0, 0.0], [0.0, 1.0, 0.0]];
        let floor_normal = cross(
            sub(local_floor[1], local_floor[0]),
            sub(local_floor[2], local_floor[0]),
        );
        for (degrees, expected) in [(0.0_f32, true), (45.0, true), (60.0, false)] {
            let angle = degrees.to_radians() * 0.5;
            let rotation = [angle.sin(), 0.0, 0.0, angle.cos()];
            let a = local_point([0.0, 0.0, 10.0], [0.0; 3], rotation, 0.0, 2.0).unwrap();
            let b = local_point([0.0, 0.0, -10.0], [0.0; 3], rotation, 0.0, 2.0).unwrap();
            assert!(segment_tri_hit(a, b, local_floor).is_some());
            assert_eq!(supports_walking(floor_normal, sub(a, b)), expected);
        }
        let vertical_face = [[0.0, -1.0, -1.0], [0.0, 1.0, -1.0], [0.0, 0.0, 1.0]];
        let rotation = [0.0, 1.0, 0.0, 1.0];
        let a = local_point([0.0, 0.0, 10.0], [0.0; 3], rotation, 0.0, 3.0).unwrap();
        let b = local_point([0.0, 0.0, -10.0], [0.0; 3], rotation, 0.0, 3.0).unwrap();
        assert!(segment_tri_hit(a, b, vertical_face).is_some());
        let face_normal = cross(
            sub(vertical_face[1], vertical_face[0]),
            sub(vertical_face[2], vertical_face[0]),
        );
        assert!(supports_walking(face_normal, sub(a, b)));
    }

    #[test]
    fn ray_merge_chooses_the_nearest_source_in_both_directions() {
        use crate::vmap::nearest_hit;
        let near = Some([2.0, 0.0, 0.0]);
        let far = Some([8.0, 0.0, 0.0]);
        assert_eq!(nearest_hit([0.0; 3], near, far), near);
        assert_eq!(nearest_hit([0.0; 3], far, near), near);
        assert_eq!(nearest_hit([10.0, 0.0, 0.0], near, far), far);
        assert_eq!(nearest_hit([0.0; 3], None, near), near);
    }
}
