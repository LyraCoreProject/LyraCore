//! Map::GetWalkRandomPosition, DetourNavMeshQuery and DetourCommon at
//! vmangos d9173eca. Coordinates here are world XYZ (Detour uses YZX).
mod corridor;
use super::*;
pub(super) use corridor::corners;
use lyracore_shared::nav::polygon::{Point, Stored};
use std::collections::BTreeMap;

/// The polygons of some cells by id, read where the rows hold them.
struct Mesh<'a>(Vec<Stored<'a>>);

impl<'a> Mesh<'a> {
    /// Each cell that a polygon touches holds a copy of it.
    fn new(mut polygons: Vec<Stored<'a>>) -> Self {
        polygons.sort_by_key(|p| p.id);
        polygons.dedup_by_key(|p| p.id);
        Self(polygons)
    }

    fn find(&self, id: u32) -> Option<&Stored<'a>> {
        let at = self.0.binary_search_by_key(&id, |p| p.id).ok()?;
        Some(&self.0[at])
    }
}

impl<'a> std::ops::Index<u32> for Mesh<'a> {
    type Output = Stored<'a>;
    fn index(&self, id: u32) -> &Stored<'a> {
        self.find(id).expect("a polygon of this mesh")
    }
}

pub(crate) fn ground_point(
    ctx: &ReducerContext,
    map: u32,
    center: Point,
    radius: f32,
    mut roll: impl FnMut() -> f32,
) -> Option<Point> {
    let distance = radius * roll();

    let sampled = with_mesh(ctx, map, center, radius, Slopes::ExcludeSteep, |mesh| {
        sample(mesh, center, radius, distance, &mut roll)
    });
    if let Some(point) = sampled {
        return point;
    }
    let (sin, cos) = (roll() * std::f32::consts::TAU).sin_cos();
    valid([
        center[0] + distance * cos,
        center[1] + distance * sin,
        center[2],
    ])
}

/// RandomMovementGenerator uses the same point path as MoveSplineInit::MoveTo.
/// None means there is no polygon mesh. An empty mapped path must not fall
/// back to a straight walk when FindWalkPoly or the route search fails.
pub(crate) fn mapped_wander(
    ctx: &ReducerContext,
    map: u32,
    instance: u64,
    from: Point,
    center: Point,
    radius: f32,
) -> Option<Vec<(f32, f32, f32)>> {
    let to = with_mesh(ctx, map, center, radius, Slopes::ExcludeSteep, |mesh| {
        if radius < 0.1 {
            return Some(center);
        }
        let distance = radius * ctx.random::<f32>();
        sample(mesh, center, radius, distance, &mut || ctx.random::<f32>())
    })?;
    let Some(to) = to else {
        return Some(Vec::new());
    };
    Some(
        sample_route(
            ctx,
            map,
            instance,
            from.into(),
            to.into(),
            0.0,
            Sampling::Wander,
        )
        .points,
    )
}

// PathFinder.cpp:656–677 includes ground by default. MoveSplineInit.h:129
// excludes steep polygons on request, as RandomMovementGenerator does.
#[derive(Clone, Copy)]
pub(crate) enum Slopes {
    ExcludeSteep,
    AllowSteep,
}

impl Slopes {
    fn add_cell<'a>(self, polygons: &mut Vec<Stored<'a>>, data: &'a [u8]) -> Option<()> {
        let (ordinary, steep) = lyracore_shared::nav::polygon::cell_sections(data)?;
        add_section(polygons, ordinary)?;
        if matches!(self, Self::AllowSteep) {
            add_section(polygons, steep)?;
        }
        Some(())
    }
}

fn add_section<'a>(polygons: &mut Vec<Stored<'a>>, mut bytes: &'a [u8]) -> Option<()> {
    while !bytes.is_empty() {
        polygons.push(Stored::read(&mut bytes)?);
    }
    Some(())
}

thread_local! {
    /// Whether each generation holds a mesh, and the navigation revision that was read at. The probe costs
    /// up to 1,024 index reads. An active generation accepts no cells, and every activation changes the
    /// revision, so the answer outlives a reducer call.
    static MESHED: std::cell::RefCell<(Option<u64>, std::collections::HashMap<u64, bool>)> =
        std::cell::RefCell::default();
}

/// What `find` answers on the polygons of the cells within `radius` and five more yards of `center`.
/// None on a map without a mesh.
fn with_mesh<T>(
    ctx: &ReducerContext,
    map: u32,
    center: Point,
    radius: f32,
    slopes: Slopes,
    find: impl FnOnce(&Mesh) -> T,
) -> Option<T> {
    let timer = crate::creatures::cycle::profile::span("idle.mesh");
    if let Some(generation) =
        geometry_generation::active(ctx, GeometryKind::Navigation, map).filter(|_| nav_enabled(ctx))
    {
        // FindWalkPoly searches five yards horizontally from the authored center.
        let range = |value: f32| {
            let reach = radius + 5.0;
            cell_index(value + reach).unwrap_or(0)..=cell_index(value - reach).unwrap_or(1023)
        };
        let ys = range(center[1]);
        let cells = ctx.db.game_navigation_cell().by_generation_cell();
        // Mesh availability is map-wide. A missing tile on a loaded map
        // fails FindWalkPoly rather than drawing an unrestricted direction.
        let has_polygons = || {
            // The Host materializes the entire index range before next() returns.
            (0..1024)
                .find_map(|x| {
                    let keys = cell_key(map, x, 0)..=cell_key(map, x, 1023);
                    cells.filter((generation, keys)).next()
                })
                .is_some_and(|row| row.polygons.is_some())
        };
        let revision = super::imported_revision(ctx);
        let loaded = MESHED.with_borrow_mut(|(read_at, meshed)| {
            if *read_at != revision {
                *read_at = revision;
                meshed.clear();
            }
            *meshed.entry(generation).or_insert_with(|| {
                let _timer = crate::creatures::cycle::profile::span("idle.mesh_availability");
                has_polygons()
            })
        });
        if loaded {
            let mut rows = Vec::new();
            for x in range(center[0]) {
                let keys = cell_key(map, x, *ys.start())..=cell_key(map, x, *ys.end());
                rows.extend(cells.filter((generation, keys)).shared());
            }
            let mut polygons = Vec::new();
            for bytes in rows.iter().filter_map(|cell| cell.polygons.as_deref()) {
                slopes.add_cell(&mut polygons, bytes)?;
            }
            let mesh = Mesh::new(polygons);
            crate::creatures::cycle::profile::end(timer);
            return Some(find(&mesh));
        }
    }
    None
}

/// PathInfo::calculate takes a shortcut without a mesh or either endpoint
/// polygon. Older grid-only imports have no polygon index to consult, so
/// keep their ordinary grid search whenever navigation data is loaded.
pub(crate) fn point_path_available(
    ctx: &ReducerContext,
    map: u32,
    from: Point,
    to: Point,
    slopes: Slopes,
) -> bool {
    if !nav_enabled(ctx) {
        return false;
    }
    let on_mesh = |p| with_mesh(ctx, map, p, 0.0, slopes, |mesh| nearest(mesh, p).is_some());
    let Some(start) = on_mesh(from) else {
        return geometry_generation::active(ctx, GeometryKind::Navigation, map).is_some()
            || coverage_generation(ctx, map).is_some()
            || ctx.db.game_nav_chunk().iter().any(|row| row.map_id == map);
    };
    start && on_mesh(to) == Some(true)
}

/// Map::GetWalkHitPosition casts from the leader's nearest polygon, then checks
/// dynamic obstacles a yard above each crossing of the straight path.
pub(crate) fn walk_hit(
    ctx: &ReducerContext,
    map: u32,
    instance: u64,
    origin: Point,
    dest: Point,
) -> Option<Point> {
    let radius = squared(origin, dest).sqrt();
    with_mesh(ctx, map, origin, radius, Slopes::ExcludeSteep, |mesh| {
        trace_walk_hit(ctx, map, instance, mesh, origin, dest)
    })?
}

/// Unit::GetRandomAttackPoint casts from the target towards contact.
/// A map without a mesh uses the ordinary route. A loaded mesh with no
/// polygon near the target fails before PathInfo can take its shortcut.
pub(crate) fn attack_point(
    ctx: &ReducerContext,
    map: u32,
    instance: u64,
    origin: Point,
    dest: Point,
    bypass_ground: impl FnOnce() -> bool,
) -> Option<Point> {
    let radius = squared(origin, dest).sqrt();
    with_mesh(ctx, map, origin, radius, Slopes::ExcludeSteep, |mesh| {
        if bypass_ground() {
            return Some(dest);
        }
        trace_walk_hit(ctx, map, instance, mesh, origin, dest)
    })
    .unwrap_or(Some(dest))
}

fn trace_walk_hit(
    ctx: &ReducerContext,
    map: u32,
    instance: u64,
    mesh: &Mesh,
    origin: Point,
    dest: Point,
) -> Option<Point> {
    let mut previous = origin;
    previous[2] += 1.;
    let mut crossing = |mut next: Point| {
        next[2] += 1.;
        let hit = crate::go_collider::ray(ctx, map, instance, previous, next);
        let start = previous;
        previous = next;
        hit.map(|hit| {
            let length = (squared(start, hit) + (start[2] - hit[2]).powi(2)).sqrt();
            lerp(hit, start, (0.1 / length).min(1.))
        })
    };
    let (id, from) = nearest(mesh, origin)?;
    trace(mesh, id, from, dest, Some(origin), &mut crossing)
}

fn valid(p: Point) -> Option<Point> {
    let bound = lyracore_shared::spatial::MAP_COORD_MAX - 0.5;
    (p[0].abs() <= bound && p[1].abs() <= bound && p[2].is_finite()).then_some(p)
}

fn area(a: Point, b: Point, c: Point) -> f32 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

fn squared(a: Point, b: Point) -> f32 {
    (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)
}

fn lerp(a: Point, b: Point, t: f32) -> Point {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

fn project(a: Point, b: Point, p: Point) -> Point {
    let dot = (p[0] - a[0]) * (b[0] - a[0]) + (p[1] - a[1]) * (b[1] - a[1]);
    lerp(
        a,
        b,
        (dot / squared(a, b).max(f32::MIN_POSITIVE)).clamp(0.0, 1.0),
    )
}

fn edge(p: &Stored, i: usize) -> (Point, Point) {
    (p.vertex(i), p.vertex((i + 1) % p.sides()))
}

fn closest(poly: &Stored, p: Point) -> (Point, bool) {
    let mut best = poly.vertex(0);
    for [a, b, c, flags] in poly.triangles() {
        let [a, b, c] = [a, b, c].map(|i| poly.vertex(usize::from(i)));
        let total = area(a, b, c);
        let u = area(a, p, c) / total;
        let v = area(a, b, p) / total;
        if u >= 0.0 && v >= 0.0 && u + v <= 1.0 {
            return (
                [p[0], p[1], a[2] + u * (b[2] - a[2]) + v * (c[2] - a[2])],
                true,
            );
        }
        for (i, (from, to)) in [(a, b), (b, c), (c, a)].into_iter().enumerate() {
            if flags & (1 << (2 * i)) != 0 {
                let q = project(from, to, p);
                if squared(q, p) < squared(best, p) {
                    best = q;
                }
            }
        }
    }
    (best, false)
}

fn nearest(mesh: &Mesh, p: Point) -> Option<(u32, Point)> {
    let mut best = None;
    let mut score = f32::INFINITY;
    for poly in &mesh.0 {
        if [5.0, 5.0, 10.0].into_iter().enumerate().any(|(i, r)| {
            poly.vertices().all(|q| q[i] < p[i] - r) || poly.vertices().all(|q| q[i] > p[i] + r)
        }) {
            continue;
        }
        let (q, over) = closest(poly, p);
        let dz = (q[2] - p[2]).abs();
        let d = if over {
            (dz - poly.climb).max(0.0).powi(2)
        } else {
            squared(q, p) + dz * dz
        };
        if d < score {
            score = d;
            best = Some((poly.id, q));
        }
    }
    best.filter(|(_, q)| q[2] <= p[2] + 3.0)
}

// Internal edges carry an exact neighbour number. At tile seams Detour
// connects overlapping external edges on opposite sides within climb height.
fn portals(mesh: &Mesh, p: &Stored, i: usize) -> Vec<(u32, Point, Point)> {
    let n = p.neighbour(i);
    if n == 0 {
        return Vec::new();
    }
    let (a, b) = edge(p, i);
    if n & 0x8000 == 0 {
        let id = (p.id & 0xffff0000) | u32::from(n);
        return if mesh.find(id).is_some() {
            vec![(id, a, b)]
        } else {
            Vec::new()
        };
    }
    let mut links = Vec::new();
    for other in mesh.0.iter().filter(|q| q.id >> 16 != p.id >> 16) {
        for j in 0..other.sides() {
            if other.neighbour(j) != (n ^ 4) {
                continue;
            }
            let (c, d) = edge(other, j);
            let axis = usize::from(n & 2 != 0);
            let fixed = 1 - axis;
            if (a[fixed] - c[fixed]).abs() > 0.01 {
                continue;
            }
            let lo = a[axis].min(b[axis]).max(c[axis].min(d[axis]));
            let hi = a[axis].max(b[axis]).min(c[axis].max(d[axis]));
            if hi - lo < 0.02 {
                continue;
            }
            let at = |x: f32| lerp(a, b, (x - a[axis]) / (b[axis] - a[axis]));
            let (u, v) = (at(lo + 0.01), at(hi - 0.01));
            let dz = |q: Point| q[2] - project(c, d, q)[2];
            if dz(u) * dz(v) <= 0.0 || dz(u).abs().min(dz(v).abs()) <= 2.0 * other.climb {
                // dtLink stores the overlap as two unsigned bytes along this edge.
                let portal = |x: f32| {
                    let t = (x - a[axis]) / (b[axis] - a[axis]);
                    lerp(a, b, (t.clamp(0.0, 1.0) * 255.0) as u8 as f32 / 255.0)
                };
                links.push((other.id, portal(lo), portal(hi)));
            }
        }
    }
    links
}

/// A transport has one tile. Follow the connected polygons in local coordinates
/// so that a ship turn carries every waypoint along with the passenger.
pub(crate) fn deck_path(bytes: &[u8], from: Point, to: Point) -> Option<Vec<Point>> {
    use std::collections::VecDeque;
    let bytes = bytes.strip_prefix(&[1])?;
    // The import stores a deck as it comes.
    let mut unchecked = bytes;
    while !unchecked.is_empty() {
        lyracore_shared::nav::polygon::Polygon::read(&mut unchecked)?;
    }
    let mut polygons = Vec::new();
    add_section(&mut polygons, bytes)?;
    // The last polygon of an id counts.
    polygons.reverse();
    let mesh = Mesh::new(polygons);
    let (start, _) = nearest(&mesh, from)?;
    let (end, destination) = nearest(&mesh, to)?;
    let mut queue = VecDeque::from([start]);
    let mut previous = BTreeMap::from([(start, (start, from))]);
    while let Some(id) = queue.pop_front() {
        if id == end {
            let mut route = vec![destination];
            let mut current = end;
            while current != start {
                let (parent, point) = previous[&current];
                route.push(point);
                current = parent;
            }
            route.reverse();
            return Some(route);
        }
        let poly = &mesh[id];
        for i in 0..poly.sides() {
            for (next, a, b) in portals(&mesh, poly, i) {
                if let std::collections::btree_map::Entry::Vacant(slot) = previous.entry(next) {
                    slot.insert((id, lerp(a, b, 0.5)));
                    queue.push_back(next);
                }
            }
        }
    }
    None
}

fn random_poly(
    mesh: &Mesh,
    start: u32,
    center: Point,
    radius: f32,
    roll: &mut impl FnMut() -> f32,
) -> u32 {
    let mut nodes = FxHashMap::from_iter([(start, (center, 0.0_f32, false))]);
    let mut open = vec![start];
    let mut selected = start;
    let mut sum = 0.0;
    while !open.is_empty() {
        let (idx, _) = open
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| nodes[*a].1.total_cmp(&nodes[*b].1))
            .unwrap();
        let id = open.swap_remove(idx);
        let (pos, cost, closed) = nodes.get_mut(&id).unwrap();
        *closed = true;
        let (pos, cost) = (*pos, *cost);
        let p = &mesh[id];
        let weight = fan(p).map(|(b, c)| area(p.vertex(0), b, c)).sum::<f32>();
        sum += weight;
        if roll() * sum <= weight {
            selected = id;
        }
        for i in 0..p.sides() {
            for (next, a, b) in portals(mesh, p, i) {
                if squared(center, project(a, b, center)) > radius * radius {
                    continue;
                }
                if nodes.len() >= 2048 && !nodes.contains_key(&next) {
                    continue;
                }
                let (q, best, closed) =
                    nodes
                        .entry(next)
                        .or_insert((lerp(a, b, 0.5), f32::INFINITY, false));
                let total = cost + (squared(pos, *q) + (pos[2] - q[2]).powi(2)).sqrt();
                if !*closed && total < *best {
                    if best.is_infinite() {
                        open.push(next);
                    }
                    *best = total;
                }
            }
        }
    }
    selected
}

/// The sides of the outline that do not touch its first corner.
fn fan<'a>(p: &'a Stored) -> impl Iterator<Item = (Point, Point)> + use<'a> {
    (1..p.sides() - 1).map(|i| (p.vertex(i), p.vertex(i + 1)))
}

fn random_point(p: &Stored, s: f32, t: f32) -> Point {
    let a = p.vertex(0);
    let mut threshold = s * fan(p).map(|(b, c)| area(a, b, c).max(0.001)).sum::<f32>();
    for (b, c) in fan(p) {
        let weight = area(a, b, c);
        if threshold < weight {
            let u = threshold / weight;
            let v = t.sqrt();
            return std::array::from_fn(|i| (1.0 - v) * a[i] + (1.0 - u) * v * b[i] + u * v * c[i]);
        }
        threshold -= weight;
    }
    lerp(a, p.vertex(p.sides() - 1), t.sqrt())
}

fn cast(mesh: &Mesh, id: u32, from: Point, end: Point) -> Option<Point> {
    trace(mesh, id, from, end, None, &mut |_| None)
}

fn trace(
    mesh: &Mesh,
    mut id: u32,
    from: Point,
    mut end: Point,
    walk_origin: Option<Point>,
    crossing: &mut impl FnMut(Point) -> Option<Point>,
) -> Option<Point> {
    let mut last = id;
    // Random points keep ten visited references, walk hits keep fifty.
    let capacity = if walk_origin.is_some() { 50 } else { 10 };
    for visited in 0..mesh.0.len() {
        if visited < capacity {
            last = id;
        }
        let p = &mesh[id];
        let mut exit = None;
        let mut t = 1.0;
        for i in 0..p.sides() {
            let (a, b) = edge(p, i);
            let start = area(a, b, from);
            let finish = area(a, b, end);
            if finish < 0.0 && start > finish && start / (start - finish) < t {
                t = start / (start - finish);
                exit = Some(i);
            }
        }
        let Some(i) = exit else { break };
        let hit = lerp(from, end, t);
        if let Some((next, _, _)) = portals(mesh, p, i)
            .into_iter()
            .find(|&(_, a, b)| squared(hit, project(a, b, hit)) < 0.0001)
        {
            if walk_origin.is_some() && visited < 19 {
                if let Some(blocked) = crossing(closest(p, hit).0) {
                    return valid(blocked);
                }
            }
            id = next;
            continue;
        }
        if let Some(origin) = walk_origin {
            if t == 0. {
                return None;
            }
            end = lerp(origin, end, t);
            break;
        }
        let (a, b) = edge(p, i);
        let offset = 0.5 / squared(a, b).sqrt();
        end[0] -= (b[1] - a[1]) * offset;
        end[1] += (b[0] - a[0]) * offset;
        break;
    }
    let q = closest(&mesh[last], end).0;
    valid(crossing(q).unwrap_or(q))
}

fn sample(
    mesh: &Mesh,
    center: Point,
    radius: f32,
    distance: f32,
    roll: &mut impl FnMut() -> f32,
) -> Option<Point> {
    let (start, from) = nearest(mesh, center)?;
    let id = random_poly(mesh, start, from, radius, roll);
    let q = valid(random_point(&mesh[id], roll(), roll()))?;
    let d = squared(center, q).sqrt();
    if d == 0.0 {
        return None;
    }
    let mut end = center;
    for i in 0..2 {
        end[i] += distance * (center[i] - q[i]) / d;
    }
    cast(mesh, start, from, end)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lyracore_shared::nav::polygon::Polygon;

    /// `polygons` as a cell holds them.
    pub(super) fn section(polygons: &[Polygon]) -> Vec<u8> {
        let mut bytes = Vec::new();
        for polygon in polygons {
            polygon.append(&mut bytes);
        }
        bytes
    }

    pub(super) fn mesh(section: &[u8]) -> Mesh<'_> {
        let mut polygons = Vec::new();
        add_section(&mut polygons, section).unwrap();
        Mesh::new(polygons)
    }

    pub(super) fn square(id: u32, x: f32, width: f32) -> Polygon {
        Polygon {
            id,
            climb: 1.0,
            vertices: vec![
                [x, -1., 2.],
                [x + width, -1., 2.],
                [x + width, 1., 2.],
                [x, 1., 2.],
            ],
            neighbours: vec![0; 4],
            detail: Vec::new(),
            triangles: vec![[0, 1, 2, 5], [0, 2, 3, 20]],
        }
    }

    #[test]
    fn the_last_polygon_of_an_id_counts_on_a_deck() {
        let deck = [&[1][..], &section(&[square(7, 0., 1.), square(7, 20., 1.)])].concat();
        let across = |x| deck_path(&deck, [x, 0., 2.], [x + 0.5, 0., 2.]);
        assert!(across(0.25).is_none());
        assert!(across(20.25).is_some());
    }

    #[test]
    fn a_deck_route_crosses_only_connected_model_polygons() {
        let mut left = square(1, -2.0, 2.0);
        let right = square(2, 0.0, 2.0);
        let route = |start: &Polygon| {
            let polygons = section(&[start.clone(), right.clone()]);
            deck_path(
                &[&[1][..], &polygons].concat(),
                [-1.0, 0.0, 2.0],
                [1.0, 0.0, 2.0],
            )
        };
        assert!(route(&left).is_none());
        left.neighbours[1] = 2;
        assert_eq!(route(&left).unwrap(), [[0.0, 0.0, 2.0], [1.0, 0.0, 2.0]]);
    }

    #[test]
    fn command_three_samples_reachable_polygons_and_clips_the_opposite_ray() {
        let mut start = square(1, -1., 2.);
        let mut east = square(2, 1., 6.);
        start.neighbours[1] = 2;
        east.neighbours[3] = 1;
        let polygons = section(&[start, east, square(3, -11., 10.)]);
        let mesh = mesh(&polygons);
        // The eastern portal touches the circle. Its full polygon has three
        // times the start area. The larger western polygon has no portal.
        let center = [0., 0., 2.5];
        for (draw, id) in [(0.74, 2), (0.76, 1)] {
            let mut rolls = [0.5, draw].into_iter();
            assert_eq!(
                random_poly(&mesh, 1, center, 2., &mut || rolls.next().unwrap()),
                id
            );
            assert_eq!(rolls.next(), None);
        }
        // The diagonal midpoint of the east polygon is (4,0). Cast west,
        // offset the endpoint by the inward wall normal, then project.
        for (distance, x) in [(1.25, -0.75), (2., -1.)] {
            let mut rolls = [0.5, 0.74, 0.5, 0.25].into_iter();
            assert_eq!(
                sample(&mesh, center, 2., distance, &mut || rolls.next().unwrap()),
                Some([x, 0., 2.])
            );
        }
        assert_eq!(cast(&mesh, 1, center, [4., 0., 2.]), Some([4., 0., 2.]));
        assert_eq!(nearest(&mesh, [0., 0., -2.]), None);
    }

    #[test]
    fn walk_hit_needs_a_start_polygon_within_five_yards_on_the_targets_floor() {
        let polygons = section(&[square(1, -1., 2.)]);
        let mesh = mesh(&polygons);
        assert!(nearest(&Mesh::new(Vec::new()), [0., 0., 2.]).is_none());
        assert!(nearest(&mesh, [6., 0., 2.]).is_some());
        assert!(nearest(&mesh, [6.1, 0., 2.]).is_none());
        assert!(nearest(&mesh, [0., 0., -1.1]).is_none());
    }

    #[test]
    fn formation_ray_clips_at_the_wall_on_the_leaders_floor() {
        let polygons = section(&[square(1, -1., 2.)]);
        let mesh = mesh(&polygons);
        let origin = [0., 0., 2.];
        let slot = [4., 2., -8.];
        assert_eq!(
            trace(&mesh, 1, origin, slot, Some(origin), &mut |_| None),
            Some([1., 0.5, 2.])
        );
        assert_eq!(
            trace(&mesh, 1, origin, slot, Some(origin), &mut |_| Some([
                0.4, 0.2, 3.
            ])),
            Some([0.4, 0.2, 3.])
        );
    }

    #[test]
    fn ray_uses_the_tenth_visited_polygon_and_detail_height() {
        let row = (1..=12).map(|id| {
            let mut p = square(id, (id - 1) as f32, 1.);
            p.neighbours[1] = id as u16 + 1;
            p.neighbours[3] = id as u16 - 1;
            p
        });
        let polygons = section(&row.collect::<Vec<_>>());
        assert_eq!(
            cast(&mesh(&polygons), 1, [0.5, 0., 2.], [11.5, 0., 2.]),
            Some([10., 0., 2.])
        );
        let mut p = square(1, -1., 2.);
        p.detail.push([0., 0., 3.]);
        p.triangles = vec![[0, 1, 4, 1], [1, 2, 4, 1], [2, 3, 4, 1], [3, 0, 4, 1]];
        let polygons = section(&[p]);
        assert_eq!(
            closest(&mesh(&polygons)[1], [0.5, 0., 0.]),
            ([0.5, 0., 2.5], true)
        );
    }

    #[test]
    fn a_mesh_holds_a_polygon_of_several_cells_once_and_in_the_order_of_ids() {
        let polygons = section(&[square(7, 0., 1.), square(3, 1., 1.), square(7, 0., 1.)]);
        let mesh = mesh(&polygons);
        assert_eq!(mesh.0.iter().map(|p| p.id).collect::<Vec<_>>(), [3, 7]);
        assert_eq!(mesh[7].vertex(1), [1., -1., 2.]);
        assert!(mesh.find(4).is_none());
    }
}
