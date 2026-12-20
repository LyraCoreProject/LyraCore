//! Detour's polygon search and string pulling for a bounded point movement.
//! Portal endpoints are in world XY, so positive area means left.
use super::{area, lerp, local_mesh, nearest, portals, squared, Mesh, Point};
use spacetimedb::ReducerContext;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap};

#[derive(Clone, Copy)]
struct Portal {
    left: Point,
    right: Point,
}

struct Visit {
    cost: f32,
    parent: u32,
    via: Portal,
}

pub(in crate::nav) fn corners(
    ctx: &ReducerContext,
    map: u32,
    from: Point,
    to: Point,
) -> Option<Vec<(f32, f32)>> {
    let radius = squared(from, to).sqrt() * 0.5;
    if radius > lyracore_shared::movement_path::MAX_DISTANCE * 0.5 {
        return None;
    }
    let mesh = local_mesh(ctx, map, lerp(from, to, 0.5), radius + 8.0)?;
    let path = search(&mesh, from, to)?;
    Some(pull(from, &path))
}

fn distance(a: Point, b: Point) -> f32 {
    (squared(a, b) + (a[2] - b[2]).powi(2)).sqrt()
}

// dtNavMeshQuery::findPath measures the cost between portal midpoints,
// including the final distance from the last portal to the destination.
fn search(mesh: &Mesh, from: Point, to: Point) -> Option<Vec<Portal>> {
    let (start, _) = nearest(mesh, from)?;
    let (goal, _) = nearest(mesh, to)?;
    let mut visits = BTreeMap::from([(
        start,
        Visit {
            cost: 0.,
            parent: start,
            via: Portal {
                left: from,
                right: from,
            },
        },
    )]);
    let mut open = BinaryHeap::from([Reverse((0u32, start, 0u32))]);
    while let Some(Reverse((_, id, stamp))) = open.pop() {
        let visit = &visits[&id];
        let cost = visit.cost;
        if cost.to_bits() != stamp {
            continue;
        }
        if id == goal {
            let mut path = vec![Portal {
                left: to,
                right: to,
            }];
            let mut current = goal;
            while current != start {
                let step = &visits[&current];
                path.push(step.via);
                current = step.parent;
            }
            path.reverse();
            return Some(path);
        }
        let at = lerp(visit.via.left, visit.via.right, 0.5);
        let poly = &mesh[&id];
        for i in 0..poly.vertices.len() {
            for (next, a, b) in portals(mesh, poly, i) {
                let mid = lerp(a, b, 0.5);
                let candidate = cost + distance(at, mid);
                if visits.get(&next).is_some_and(|v| v.cost <= candidate) {
                    continue;
                }
                if visits.len() >= 512 {
                    return None;
                }
                // External portals can be clipped in either edge direction.
                let via = if squared(poly.vertices[i], a) <= squared(poly.vertices[i], b) {
                    Portal { left: b, right: a }
                } else {
                    Portal { left: a, right: b }
                };
                visits.insert(
                    next,
                    Visit {
                        cost: candidate,
                        parent: id,
                        via,
                    },
                );
                let score = candidate + distance(mid, to) * if next == goal { 1.0 } else { 0.999 };
                open.push(Reverse((score.to_bits(), next, candidate.to_bits())));
            }
        }
    }
    None
}

// Tighten both sides until the next portal crosses one of them. That
// side's vertex becomes the next corner and starts a new funnel.
fn pull(mut apex: Point, path: &[Portal]) -> Vec<(f32, f32)> {
    let mut result = Vec::new();
    let mut index = 0;
    let (mut left, mut right) = ((apex, 0), (apex, 0));
    while index < path.len() {
        let p = path[index];
        let mut turn = None;
        if area(apex, right.0, p.right) >= 0. {
            if squared(right.0, apex) == 0. || area(apex, left.0, p.right) < 0. {
                right = (p.right, index);
            } else {
                turn = Some(left);
            }
        }
        if turn.is_none() && area(apex, left.0, p.left) <= 0. {
            if squared(left.0, apex) == 0. || area(apex, right.0, p.left) > 0. {
                left = (p.left, index);
            } else {
                turn = Some(right);
            }
        }
        if let Some((corner, at)) = turn {
            if squared(corner, apex) != 0. {
                result.push((corner[0], corner[1]));
            }
            apex = corner;
            left = (apex, at);
            right = left;
            index = at + 1;
        } else {
            index += 1;
        }
    }
    if let Some(end) = path.last() {
        let dest = (end.left[0], end.left[1]);
        if result.last() != Some(&dest) {
            result.push(dest);
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn point_path_turns_at_the_inner_corner_and_skips_open_portals() {
        let mut first = super::super::tests::square(1, 0., 2.);
        let mut second = super::super::tests::square(2, 2., 2.);
        let mut third = super::super::tests::square(3, 2., 2.);
        for p in &mut third.vertices {
            p[1] += 2.;
        }
        first.neighbours[1] = 2;
        second.neighbours[2] = 3;
        let mut mesh = Mesh::from([(1, first), (2, second), (3, third)]);
        let from = [0.5, 0., 2.];
        let to = [2.5, 2.5, 2.];
        assert_eq!(
            pull(from, &search(&mesh, from, to).unwrap()),
            [(2., 1.), (2.5, 2.5)]
        );
        let straight = [3.5, 0., 2.];
        assert_eq!(
            pull(from, &search(&mesh, from, straight).unwrap()),
            [(3.5, 0.)]
        );
        // A leg beginning exactly at the shared vertex must move past it.
        let vertex = [2., 1., 2.];
        assert_eq!(
            pull(vertex, &search(&mesh, vertex, to).unwrap()),
            [(2.5, 2.5)]
        );
        mesh.remove(&2);
        assert!(search(&mesh, from, to).is_none());
    }
}
