//! Detour's polygon search and string pulling for a bounded point movement.
//! Portal endpoints are in world XY, so positive area means left.
use super::{area, closest, lerp, local_mesh, nearest, portals, squared, Mesh, Point};
use crate::nav::RouteStatus;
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

pub(in crate::nav) struct Corridor {
    pub(in crate::nav) points: Vec<(f32, f32)>,
    // Different floors can have the same XY. Preserve the reachable
    // polygon's height and the search outcome through string pulling.
    pub(in crate::nav) status: RouteStatus,
    pub(in crate::nav) end: Point,
}

pub(in crate::nav) fn corners(
    ctx: &ReducerContext,
    map: u32,
    from: Point,
    to: Point,
) -> Option<Corridor> {
    let radius = squared(from, to).sqrt() * 0.5;
    if radius > lyracore_shared::movement_path::MAX_DISTANCE * 0.5 {
        return None;
    }
    let mesh = local_mesh(ctx, map, lerp(from, to, 0.5), radius + 8.0)?;
    search(&mesh, from, to, 512)
}

fn distance(a: Point, b: Point) -> f32 {
    (squared(a, b) + (a[2] - b[2]).powi(2)).sqrt()
}

// dtNavMeshQuery::findPath measures the cost between portal midpoints,
// including the final distance from the last portal to the destination.
fn search(mesh: &Mesh, from: Point, to: Point, limit: usize) -> Option<Corridor> {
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
    let mut best = start;
    let mut remaining = distance(from, to);
    let mut open = BinaryHeap::from([Reverse((0u32, start, 0u32))]);
    while let Some(Reverse((_, id, stamp))) = open.pop() {
        let visit = &visits[&id];
        let cost = visit.cost;
        if cost.to_bits() != stamp {
            continue;
        }
        if id == goal {
            best = goal;
            break;
        }
        let at = lerp(visit.via.left, visit.via.right, 0.5);
        let gap = distance(at, to);
        if gap < remaining {
            remaining = gap;
            best = id;
        }
        let poly = &mesh[&id];
        for i in 0..poly.vertices.len() {
            for (next, a, b) in portals(mesh, poly, i) {
                let mid = lerp(a, b, 0.5);
                let tail = distance(mid, to);
                let candidate = cost + distance(at, mid) + if next == goal { tail } else { 0. };
                match visits.get(&next) {
                    Some(v) if v.cost <= candidate => continue,
                    None if visits.len() >= limit => continue,
                    _ => {}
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
                let score = candidate + if next == goal { 0. } else { tail * 0.999 };
                open.push(Reverse((score.to_bits(), next, candidate.to_bits())));
            }
        }
    }
    // PathFinder.cpp:390–395,884–887 at d9173eca. An incomplete
    // corridor ends on its last reachable polygon. This includes detours
    // that leave our bounded mesh or exhaust the node pool. Neither is
    // evidence that a direct segment across the gap is walkable.
    let (status, end) = if best == goal {
        (RouteStatus::Complete, to)
    } else {
        (RouteStatus::Partial, closest(&mesh[&best], to).0)
    };
    let mut path = vec![Portal {
        left: end,
        right: end,
    }];
    while best != start {
        let step = &visits[&best];
        path.push(step.via);
        best = step.parent;
    }
    path.reverse();
    Some(Corridor {
        points: pull(from, &path),
        status,
        end,
    })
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
    use super::super::tests::square;
    use super::*;

    #[test]
    fn point_path_turns_at_the_inner_corner_and_skips_open_portals() {
        let mut first = square(1, 0., 2.);
        let mut second = square(2, 2., 2.);
        let mut third = square(3, 2., 2.);
        for p in &mut third.vertices {
            p[1] += 2.;
        }
        first.neighbours[1] = 2;
        second.neighbours[2] = 3;
        let mut mesh = Mesh::from([(1, first), (2, second), (3, third)]);
        let from = [0.5, 0., 2.];
        let to = [2.5, 2.5, 2.];
        assert_eq!(
            search(&mesh, from, to, 512).unwrap().points,
            [(2., 1.), (2.5, 2.5)]
        );
        let straight = [3.5, 0., 2.];
        assert_eq!(
            search(&mesh, from, straight, 512).unwrap().points,
            [(3.5, 0.)]
        );
        // A leg beginning exactly at the shared vertex must move past it.
        let vertex = [2., 1., 2.];
        assert_eq!(search(&mesh, vertex, to, 512).unwrap().points, [(2.5, 2.5)]);
        mesh.remove(&2);
        let partial = search(&mesh, from, to, 512).unwrap();
        assert_eq!(partial.points, [(2., 1.)]);
        assert_eq!(partial.status, RouteStatus::Partial);
        assert_eq!(partial.end, [2., 1., 2.]);
        mesh.remove(&3);
        assert!(search(&mesh, from, [20., 0., 2.], 512).is_none());
    }

    #[test]
    fn disconnected_upper_deck_keeps_the_lower_floor_at_the_requested_xy() {
        let lower = square(1, 0., 8.);
        let mut upper = square(2, 0., 8.);
        for p in &mut upper.vertices {
            p[2] = 8.;
        }
        let mesh = Mesh::from([(1, lower), (2, upper)]);
        let from = [1., 0., 2.];
        let to = [7., 0., 8.];
        let path = search(&mesh, from, to, 512).unwrap();
        assert_eq!(path.points, [(7., 0.)]);
        assert_eq!(path.status, RouteStatus::Partial);
        assert_eq!(path.end, [7., 0., 2.]);
        for xy in [(4., 0.), (7., 0.)] {
            assert_eq!(
                crate::nav::height_on_segment(from.into(), path.end.into(), xy),
                2.
            );
        }
        let on_deck = search(&mesh, from, path.end, 512).unwrap();
        assert_eq!(on_deck.points, path.points);
        assert_eq!(on_deck.status, RouteStatus::Complete);
    }

    #[test]
    fn cheaper_total_route_can_replace_an_entrance_even_with_a_full_node_pool() {
        // Two openings on the north edge. The east one is cheaper to
        // enter from x=6, but the west one ends much closer to x=2.5.
        let mut start = square(1, 0., 10.);
        start.vertices.insert(3, [5., 1., 2.]);
        start.neighbours = vec![0, 0, 2, 2, 0];
        start.triangles = vec![[0, 1, 2, 5], [0, 2, 3, 4], [0, 3, 4, 20]];
        let mut end = square(2, 0., 10.);
        for p in &mut end.vertices {
            p[1] += 2.;
        }
        let mesh = Mesh::from([(1, start), (2, end)]);
        let from = [6., 0., 2.];
        let to = [2.5, 2., 2.];
        let path = search(&mesh, from, to, 2).unwrap();
        // The direct segment crosses the west opening. The east one
        // would require a bend around (5, 1).
        assert_eq!(path.points, [(2.5, 2.)]);
        assert_eq!(path.status, RouteStatus::Complete);
        let limited = search(&mesh, from, to, 1).unwrap();
        assert_eq!(limited.status, RouteStatus::Partial);
        assert_eq!(limited.end, [2.5, 1., 2.]);
    }
}
