//! Detour's polygon search and string pulling for a bounded point movement.
//! Portal endpoints are in world XY, so positive area means left.
use super::{area, closest, lerp, nearest, portals, squared, with_mesh, Mesh, Point};
use crate::nav::RouteStatus;
use spacetimedb::ReducerContext;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap};

#[derive(Clone, Copy)]
struct Portal {
    next: u32,
    left: Point,
    right: Point,
}

struct Visit {
    position: Point,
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
    slopes: super::Slopes,
) -> Option<Corridor> {
    let radius = squared(from, to).sqrt() * 0.5;
    if radius > lyracore_shared::movement_path::MAX_DISTANCE * 0.5 {
        return None;
    }
    let center = lerp(from, to, 0.5);
    with_mesh(ctx, map, center, radius + 8.0, slopes, |mesh| {
        search(mesh, from, to, 512)
    })?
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
            position: from,
            cost: 0.,
            parent: start,
            via: Portal {
                next: start,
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
        let at = visit.position;
        let gap = distance(at, to);
        if gap < remaining {
            remaining = gap;
            best = id;
        }
        let poly = &mesh[id];
        for i in 0..poly.sides() {
            for (next, a, b) in portals(mesh, poly, i) {
                // DetourNavMeshQuery.cpp:1041–1079 (d9173eca) fixes a
                // node's position on discovery. A better parent changes
                // the corridor, not the point used to compare costs.
                // Compare parallel openings from one parent separately.
                // External links can enter on different tile sides.
                let prior = visits.get(&next);
                let mid = match prior {
                    Some(v) if v.parent != id && v.parent >> 16 == id >> 16 => v.position,
                    _ => lerp(a, b, 0.5),
                };
                let tail = distance(mid, to);
                let candidate = cost + distance(at, mid) + if next == goal { tail } else { 0. };
                match prior {
                    Some(v) if v.cost <= candidate => continue,
                    None if visits.len() >= limit => continue,
                    _ => {}
                }
                // External portals can be clipped in either edge direction.
                let (left, right) = if squared(poly.vertex(i), a) <= squared(poly.vertex(i), b) {
                    (b, a)
                } else {
                    (a, b)
                };
                let via = Portal { next, left, right };
                visits.insert(
                    next,
                    Visit {
                        position: mid,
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
        (RouteStatus::Partial, closest(&mesh[best], to).0)
    };
    let mut path = vec![Portal {
        next: best,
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
        points: steer(mesh, start, from, &path),
        status,
        end,
    })
}

// PathFinder.cpp:805–837,910–941. Only the end or an off-mesh link
// snaps. Our portals are ordinary walk edges. Take the full step through
// a corner if the outgoing surface supports it, then pull the remaining
// corridor again from the new position. The caller still tests every
// segment against terrain, collision and the packed wire route.
fn steer(mesh: &Mesh, mut first: u32, mut from: Point, mut path: &[Portal]) -> Vec<(f32, f32)> {
    use lyracore_shared::movement_path::MAX_POINTS;
    let mut points = Vec::new();
    let Some(end) = path.last() else {
        return points;
    };
    'corridor: while let Some((corner, at)) = next_corner(from, path) {
        // Keep the funnel target until the turn. Pulling again before
        // consuming the crossed portals would steer back through them.
        let (landing, passed) = loop {
            let len = squared(from, corner).sqrt();
            let step = crate::nav::steering_stride(len);
            // getSteerTarget skips a normal corner within 0.4 yards.
            // Only skip the last bend when a polygon ray reaches the
            // destination on the same floor, even outside this corridor.
            if len < 0.4
                && next_corner(corner, &path[at + 1..]).is_none()
                && clear_finish(mesh, first, &path[..at], from, end)
            {
                break 'corridor;
            }
            if len <= step {
                break through_corner(mesh, from, corner, &path[at..path.len() - 1], len, step);
            }
            from = lerp(from, corner, step / len);
            points.push((from[0], from[1]));
            if points.len() == MAX_POINTS {
                break 'corridor;
            }
        };
        first = path[at + passed].next;
        path = &path[at + passed + 1..];
        if squared(from, landing) == 0. {
            continue;
        }
        from = landing;
        points.push((from[0], from[1]));
        if points.len() == MAX_POINTS {
            break 'corridor;
        }
    }
    points.push((end.left[0], end.left[1]));
    points
}

fn clear_finish(mesh: &Mesh, first: u32, crossed: &[Portal], from: Point, end: &Portal) -> bool {
    // A vertex can belong to several portals. Start the ray on the
    // approach polygon, before crossing any of the coincident edges.
    let mut approach = crossed.iter().rev().map(|p| p.next).chain([first]);
    let Some((id, start)) = approach.find_map(|id| {
        let (point, inside) = closest(&mesh[id], from);
        inside.then_some((id, point))
    }) else {
        return false;
    };
    let goal = closest(&mesh[end.next], end.left).0;
    squared(goal, end.left) == 0.
        && super::trace(mesh, id, start, goal, Some(start), &mut |_| None)
            .is_some_and(|hit| squared(hit, goal) == 0. && (hit[2] - goal[2]).abs() < 0.01)
}

// Several portals can meet at a single vertex. Only continue into
// convex polygons connected there. An unsupported extension stops at
// the corner instead of cutting a wall or jumping to another floor.
fn through_corner(
    mesh: &Mesh,
    from: Point,
    corner: Point,
    path: &[Portal],
    len: f32,
    step: f32,
) -> (Point, usize) {
    if len < 0.4 {
        return (corner, 0);
    }
    let beyond = lerp(from, corner, step / len);
    for (i, portal) in path.iter().take(16).enumerate() {
        if squared(corner, super::project(portal.left, portal.right, corner)) > 0.0001 {
            break;
        }
        if closest(&mesh[portal.next], beyond).1 {
            return (beyond, i);
        }
    }
    (corner, 0)
}

// Tighten both sides until one crosses the other. Return the portal
// as well as its corner so even coincident turns consume the corridor.
fn next_corner(apex: Point, path: &[Portal]) -> Option<(Point, usize)> {
    let (mut left, mut right) = ((apex, 0), (apex, 0));
    for (index, p) in path.iter().enumerate() {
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
            // The final degenerate portal is the destination.
            return (at + 1 < path.len() && squared(corner, path.last()?.left) != 0.)
                .then_some((corner, at));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::super::tests::{mesh, section, square};
    use super::*;

    #[test]
    fn only_paths_allowing_steep_ground_can_cross_a_steep_connector() {
        use super::super::Slopes;
        let mut start = square(1, 0., 2.);
        let mut bridge = square(2, 2., 2.);
        let end = square(3, 4., 2.);
        start.neighbours[1] = 2;
        bridge.neighbours[1] = 3;
        let (ordinary, steep) = (section(&[start, end]), section(&[bridge]));
        let bytes = lyracore_shared::nav::polygon::cell_bytes(&ordinary, &steep).unwrap();
        let route = |slopes: Slopes| {
            let mut polygons = Vec::new();
            slopes.add_cell(&mut polygons, &bytes).unwrap();
            search(&Mesh::new(polygons), [1., 0., 2.], [5., 0., 2.], 3).unwrap()
        };
        assert_eq!(route(Slopes::AllowSteep).status, RouteStatus::Complete);
        assert_eq!(route(Slopes::ExcludeSteep).status, RouteStatus::Partial);
    }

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
        let polygons = [first, second, third];
        let whole = section(&polygons);
        let open = mesh(&whole);
        let from = [0.5, 0., 2.];
        let to = [2.5, 2.5, 2.];
        let turns = search(&open, from, to, 512).unwrap().points;
        assert_eq!(turns.len(), 2);
        let (x, y) = turns[0];
        assert!(x > 2. && y > 1.);
        assert!(((x - from[0]).hypot(y - from[1]) - 2.).abs() < 0.0001);
        assert_eq!(turns[1], (2.5, 2.5));
        let straight = [3.5, 0., 2.];
        assert_eq!(
            search(&open, from, straight, 512).unwrap().points,
            [(3.5, 0.)]
        );
        // A leg beginning exactly at the shared vertex must move past it.
        let vertex = [2., 1., 2.];
        assert_eq!(search(&open, vertex, to, 512).unwrap().points, [(2.5, 2.5)]);
        let gap = section(&[polygons[0].clone(), polygons[2].clone()]);
        let partial = search(&mesh(&gap), from, to, 512).unwrap();
        assert_eq!(partial.points, [(2., 1.)]);
        assert_eq!(partial.status, RouteStatus::Partial);
        assert_eq!(partial.end, [2., 1., 2.]);
        let first = section(&polygons[..1]);
        assert!(search(&mesh(&first), from, [20., 0., 2.], 512).is_none());
    }

    #[test]
    fn a_second_parent_does_not_move_the_search_node_or_force_a_short_final_turn() {
        // Four polygons within one tile. The east route reaches
        // the goal first. Moving the goal node to the west opening when
        // trying the north route would instead select a straight path.
        let mut start = square(1, 0., 2.);
        let mut east = square(2, 2., 2.);
        let mut north = square(3, 0., 2.);
        let mut goal = square(4, 2., 2.);
        for p in north.vertices.iter_mut().chain(&mut goal.vertices) {
            p[1] += 2.;
        }
        start.neighbours = vec![0, 2, 3, 0];
        east.neighbours[2] = 4;
        north.neighbours[1] = 4;
        let without_north = section(&[start.clone(), east.clone(), goal.clone()]);
        let polygons = section(&[start, east, north, goal]);
        let from = [0.6, -0.8, 2.];
        let to = [3.3, 2.9, 2.];
        let path = search(&mesh(&polygons), from, to, 4).unwrap();
        // One stride leaves 0.28 yd to the corner. The finish can cross
        // the north polygon directly, but cannot cross a missing polygon.
        assert_eq!(path.points.len(), 2);
        let (x, y) = path.points[0];
        assert!((x - 1.828).abs() < 0.001 && (y - 0.779).abs() < 0.001);
        assert_eq!(path.points[1], (3.3, 2.9));
        let blocked = search(&mesh(&without_north), from, to, 4).unwrap();
        assert_eq!(blocked.points, [path.points[0], (2., 1.), (3.3, 2.9)]);
    }

    #[test]
    fn a_turn_cannot_extend_through_a_wall_to_a_later_polygon() {
        let polygons = section(&[square(1, 0., 2.), square(2, 2., 2.)]);
        let mesh = mesh(&polygons);
        let from = [0.5, 0., 2.];
        let corner = [2., 0., 2.];
        let portal = Portal {
            left: corner,
            right: [2., 1., 2.],
            next: 1,
        };
        let distant = Portal {
            left: [2., 0.5, 2.],
            right: [2., 1., 2.],
            next: 2,
        };
        assert_eq!(
            through_corner(&mesh, from, corner, &[portal, distant], 1.5, 2.),
            (corner, 0)
        );
        assert_eq!(
            through_corner(
                &mesh,
                from,
                corner,
                &[Portal { next: 2, ..portal }],
                1.5,
                2.
            ),
            ([2.5, 0., 2.], 0)
        );
    }

    #[test]
    fn disconnected_upper_deck_keeps_the_lower_floor_at_the_requested_xy() {
        let lower = square(1, 0., 8.);
        let mut upper = square(2, 0., 8.);
        for p in &mut upper.vertices {
            p[2] = 8.;
        }
        let polygons = section(&[lower, upper]);
        let mesh = mesh(&polygons);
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
        let polygons = section(&[start, end]);
        let mesh = mesh(&polygons);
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
