//! The route graph (ENG-PHYS, Route graph): the cooker builds a region's navmesh tiles with
//! the run-time generator and settings, on all cores, links them into one navmesh, and keeps
//! only each polygon's outline and its links to neighbors, with the portal between them.
//! Routes are found on it by A* over the polygons, from portal midpoint to portal midpoint as
//! Detour searches, then pulled straight through the portals.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap, HashMap, HashSet};
use std::fmt;
use std::ops::Range;
use std::sync::{Mutex, PoisonError};

use mudwright_core::math::Vec3;
use mudwright_navigation as recast;

use super::{NavAgent, NavError, PATH_EXTENTS, TILE_SIZE, TileCoord, TileInput, nav_error};
use crate::world::PhysicsWorld;

/// How much the search's estimate of the rest of a route undercounts it, as Detour's does.
const HEURISTIC_SCALE: f32 = 0.999;

/// How close two route points are to count as one, in meters.
const SAME_POINT: f32 = 1.0 / 16384.0;

/// A polygon of the route graph: its corners and its links, as ranges of the graph's lists.
#[derive(Clone, Copy, Debug)]
struct Poly {
    verts: u32,
    nverts: u8,
    link: bool,
    edges: u32,
    nedges: u32,
}

/// A link from a polygon to a neighbor, with the portal between them seen from the polygon,
/// and the side of the tile it crosses to (0 within the tile).
#[derive(Clone, Copy, Debug)]
struct Edge {
    to: u32,
    left: Vec3,
    right: Vec3,
    side: u8,
}

/// A region's route graph: the adjacency of its navmesh polygons and navigation links, with
/// content as authored (ENG-PHYS, Route graph). Doors' state never enters it.
#[derive(Clone)]
pub struct RouteGraph {
    tiles: BTreeMap<TileCoord, Range<u32>>,
    polys: Vec<Poly>,
    verts: Vec<Vec3>,
    edges: Vec<Edge>,
    climb: f32,
}

impl fmt::Debug for RouteGraph {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RouteGraph")
            .field("tiles", &self.tiles.len())
            .field("polys", &self.polys.len())
            .field("edges", &self.edges.len())
            .finish()
    }
}

/// The cook cache of route graph tiles (ENG-PHYS, Route graph): each built tile's Detour
/// data, or its emptiness, keyed by a hash of the tile's build inputs. A cook through it builds
/// only the tiles whose inputs it doesn't hold, so a changed area, such as one a mod adds or
/// changes, rebuilds only the tiles it overlaps.
#[derive(Default)]
pub struct RouteTileCache {
    tiles: HashMap<u64, Option<Box<[u8]>>>,
    used: HashSet<u64>,
    builds: usize,
}

impl fmt::Debug for RouteTileCache {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RouteTileCache")
            .field("tiles", &self.tiles.len())
            .field("builds", &self.builds)
            .finish()
    }
}

impl RouteTileCache {
    /// An empty cache.
    pub fn new() -> Self {
        Self::default()
    }

    /// How many tiles cooks through it have built, cached tiles not counted.
    pub fn builds(&self) -> usize {
        self.builds
    }

    /// How many tiles it holds.
    pub fn len(&self) -> usize {
        self.tiles.len()
    }

    /// Whether it holds no tile.
    pub fn is_empty(&self) -> bool {
        self.tiles.is_empty()
    }

    /// Drops the tiles that no cook used since the last prune, so the cache holds what the
    /// current content needs.
    pub fn prune(&mut self) {
        let used = std::mem::take(&mut self.used);
        self.tiles.retain(|key, _| used.contains(key));
    }
}

/// One tile of a cook: its place, its cache key, and its data if it was built now.
struct Cooked {
    coord: TileCoord,
    key: u64,
    built: Option<Option<recast::TileData>>,
}

impl PhysicsWorld {
    /// Cooks the route graph of the tiles that hold any point from `min` to `max`, seen from
    /// above, from this world's static collision, water bodies, doorways, and navigation
    /// links, as run-time tiles are built for `agent`. The builds run on all cores; doors'
    /// state is ignored.
    pub fn cook_route_graph(
        &self,
        agent: NavAgent,
        min: Vec3,
        max: Vec3,
    ) -> Result<RouteGraph, NavError> {
        self.cook_route_graph_cached(agent, min, max, &mut RouteTileCache::new())
    }

    /// As [`PhysicsWorld::cook_route_graph`], building only the tiles whose inputs `cache`
    /// doesn't hold, and adding them to it. The graph is the same as without the cache.
    pub fn cook_route_graph_cached(
        &self,
        agent: NavAgent,
        min: Vec3,
        max: Vec3,
        cache: &mut RouteTileCache,
    ) -> Result<RouteGraph, NavError> {
        let (lo, hi) = (TileCoord::containing(min), TileCoord::containing(max));
        let coords: Vec<TileCoord> = (lo.x..=hi.x)
            .flat_map(|x| (lo.z..=hi.z).map(move |z| TileCoord { x, z }))
            .collect();
        let inputs = coords.iter().map(|&c| self.tile_input(c, agent)).collect();
        let max_tiles = u32::try_from(coords.len().max(1))
            .map_err(|_| NavError("a route graph of too many tiles".to_owned()))?;
        let mut mesh =
            recast::NavMesh::new([0.0; 3], TILE_SIZE, max_tiles, 64).map_err(nav_error)?;
        for tile in build_all(inputs, cache)? {
            cache.used.insert(tile.key);
            let data = match tile.built {
                Some(data) => {
                    cache.builds += 1;
                    let bytes = data.as_ref().map(|d| Box::from(d.bytes()));
                    cache.tiles.insert(tile.key, bytes);
                    data
                }
                None => match cache.tiles.get(&tile.key) {
                    Some(Some(bytes)) => {
                        Some(recast::TileData::from_bytes(bytes).map_err(nav_error)?)
                    }
                    _ => None,
                },
            };
            if let Some(data) = data {
                mesh.add_tile(data).map_err(nav_error)?;
            }
        }
        Ok(RouteGraph::of(&mesh, &coords, agent.step_height))
    }

    /// The extent, seen from above, of everything tile builds take in: the static colliders
    /// that characters collide with, water bodies, doorways, and both ends of every navigation
    /// link, as its lowest and highest corners at height 0; `None` if there is nothing. A
    /// region's route graph is cooked over it.
    pub fn nav_extent(&self) -> Option<(Vec3, Vec3)> {
        let mut rect: Option<[f32; 4]> = None;
        let mut add = |r: [f32; 4]| rect = Some(rect.map_or(r, |u| super::union(u, r)));
        for (handle, body) in self.rapier.bodies.iter() {
            if !self.is_nav_input(handle) {
                continue;
            }
            for c in body
                .colliders()
                .iter()
                .filter_map(|&c| self.rapier.colliders.get(c))
            {
                let aabb = c.compute_aabb();
                add([aabb.mins.x, aabb.mins.z, aabb.maxs.x, aabb.maxs.z]);
            }
        }
        let everywhere = [f32::MIN, f32::MIN, f32::MAX, f32::MAX];
        for d in self.navmesh.doors.doorways_in(everywhere) {
            add(d.rect());
        }
        for p in self.navmesh.links.ends() {
            add([p.x, p.z, p.x, p.z]);
        }
        rect.map(|[x0, z0, x1, z1]| (Vec3::new(x0, 0.0, z0), Vec3::new(x1, 0.0, z1)))
    }
}

/// Keys every tile on all cores, and builds those `cache` doesn't hold; the tiles come back
/// in coordinate order.
fn build_all(inputs: Vec<TileInput>, cache: &RouteTileCache) -> Result<Vec<Cooked>, NavError> {
    let workers = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(inputs.len().max(1));
    let queue = Mutex::new(inputs.into_iter());
    let built = Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for _ in 0..workers {
            s.spawn(|| {
                loop {
                    let next = queue.lock().unwrap_or_else(PoisonError::into_inner).next();
                    let Some(input) = next else { break };
                    let args = input.args();
                    let key = input.key(args.as_ref());
                    let tile = if cache.tiles.contains_key(&key) {
                        Ok(Cooked {
                            coord: input.coord(),
                            key,
                            built: None,
                        })
                    } else {
                        input.build_with(args.as_ref()).map(|t| Cooked {
                            coord: t.coord,
                            key,
                            built: Some(t.data),
                        })
                    };
                    built
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push(tile);
                }
            });
        }
    });
    let mut tiles = built
        .into_inner()
        .unwrap_or_else(PoisonError::into_inner)
        .into_iter()
        .collect::<Result<Vec<Cooked>, NavError>>()?;
    tiles.sort_by_key(|t| t.coord);
    Ok(tiles)
}

/// A search node's polygon, and the side of the tile it was entered across (0 within it).
type NodeKey = (u32, u8);

/// A search node: where the route enters the polygon, its cost so far, its cost with the
/// estimate of the rest, and its parent.
#[derive(Clone, Copy)]
struct Node {
    pos: Vec3,
    cost: f32,
    total: f32,
    parent: Option<NodeKey>,
    closed: bool,
}

impl RouteGraph {
    /// The graph of the tiles at `coords` of a navmesh that holds them all.
    fn of(mesh: &recast::NavMesh, coords: &[TileCoord], climb: f32) -> RouteGraph {
        let tiles: Vec<(TileCoord, recast::TileGraph)> = coords
            .iter()
            .map(|&c| (c, mesh.tile_graph(c.x, c.z)))
            .collect();
        let mut index = HashMap::new();
        for p in tiles.iter().flat_map(|(_, t)| &t.polys) {
            let next = index.len() as u32;
            index.insert(p.poly, next);
        }
        let mut graph = RouteGraph {
            tiles: BTreeMap::new(),
            polys: Vec::with_capacity(index.len()),
            verts: Vec::new(),
            edges: Vec::new(),
            climb,
        };
        for (coord, tile) in tiles {
            let first = graph.polys.len() as u32;
            // The shim reports each polygon's links right after it.
            let mut edges = tile.edges.iter().peekable();
            for p in &tile.polys {
                let (verts, first_edge) = (graph.verts.len() as u32, graph.edges.len() as u32);
                graph
                    .verts
                    .extend(p.verts.iter().map(|&v| Vec3::from_array(v)));
                while let Some(e) = edges.next_if(|e| e.from == p.poly) {
                    if let Some(&to) = index.get(&e.to) {
                        graph.edges.push(Edge {
                            to,
                            left: Vec3::from_array(e.left),
                            right: Vec3::from_array(e.right),
                            side: e.side,
                        });
                    }
                }
                graph.polys.push(Poly {
                    verts,
                    nverts: p.verts.len() as u8,
                    link: p.link,
                    edges: first_edge,
                    nedges: graph.edges.len() as u32 - first_edge,
                });
            }
            let end = graph.polys.len() as u32;
            if end > first {
                graph.tiles.insert(coord, first..end);
            }
        }
        graph
    }

    /// The number of its polygons, navigation links included.
    pub fn poly_count(&self) -> usize {
        self.polys.len()
    }

    /// The memory it takes, in bytes.
    pub fn bytes(&self) -> usize {
        size_of::<Self>()
            + self.polys.capacity() * size_of::<Poly>()
            + self.verts.capacity() * size_of::<Vec3>()
            + self.edges.capacity() * size_of::<Edge>()
            + self.tiles.len() * (size_of::<TileCoord>() + size_of::<Range<u32>>() + 16)
    }

    /// The route from `from` to `to`: the points where it turns, from `from` to `to`, both
    /// included. `None` if either lies farther from the graph than a path's ends may lie from
    /// the navmesh, or nothing connects them. The same two points always give the same route.
    pub fn route(&self, from: Vec3, to: Vec3) -> Option<Vec<Vec3>> {
        let (start, a) = self.locate(from)?;
        let (end, b) = self.locate(to)?;
        let path = self.search(start, a, end, b)?;
        let mut points = vec![from];
        for p in self.funnel(&path, a, b) {
            push(&mut points, p);
        }
        push(&mut points, to);
        Some(points)
    }

    fn poly(&self, i: u32) -> &Poly {
        &self.polys[i as usize]
    }

    fn corners(&self, poly: &Poly) -> &[Vec3] {
        &self.verts[poly.verts as usize..][..poly.nverts as usize]
    }

    fn edges(&self, poly: &Poly) -> &[Edge] {
        &self.edges[poly.edges as usize..][..poly.nedges as usize]
    }

    /// The polygon nearest `p` among those whose bounds lie within a path's reach of it, and
    /// its point nearest `p`, measured as Detour finds a path's ends.
    fn locate(&self, p: Vec3) -> Option<(u32, Vec3)> {
        let reach = Vec3::from_array(PATH_EXTENTS);
        let (lo, hi) = (
            TileCoord::containing(p - reach),
            TileCoord::containing(p + reach),
        );
        let mut best: Option<(f32, u32, Vec3)> = None;
        for x in lo.x..=hi.x {
            for z in lo.z..=hi.z {
                let Some(range) = self.tiles.get(&TileCoord { x, z }) else {
                    continue;
                };
                for i in range.clone() {
                    let poly = self.poly(i);
                    let corners = self.corners(poly);
                    let (min, max) = corners
                        .iter()
                        .fold((Vec3::MAX, Vec3::MIN), |(a, b), &v| (a.min(v), b.max(v)));
                    if poly.link || (min - reach).cmpgt(p).any() || (max + reach).cmplt(p).any() {
                        continue;
                    }
                    let (q, over) = closest(corners, p);
                    let d = if over {
                        ((q.y - p.y).abs() - self.climb).max(0.0).powi(2)
                    } else {
                        q.distance_squared(p)
                    };
                    if best.is_none_or(|b| d < b.0) {
                        best = Some((d, i, q));
                    }
                }
            }
        }
        best.map(|(_, i, q)| (i, q))
    }

    /// The polygons from `start` to `end`, by A* from portal midpoint to portal midpoint, as
    /// Detour's `findPath` searches: one node per polygon and side of the tile it was entered
    /// across, placed where it was first reached, and a better route to a node replaces its
    /// parent and cost only.
    fn search(&self, start: u32, from: Vec3, end: u32, to: Vec3) -> Option<Vec<u32>> {
        let key = |total: f32, at: NodeKey| Reverse((total.to_bits(), at));
        let estimate = from.distance(to) * HEURISTIC_SCALE;
        let mut nodes: HashMap<NodeKey, Node> = HashMap::new();
        let first = (start, 0);
        nodes.insert(
            first,
            Node {
                pos: from,
                cost: 0.0,
                total: estimate,
                parent: None,
                closed: false,
            },
        );
        let mut open = BinaryHeap::from([key(estimate, first)]);
        while let Some(Reverse((total, at))) = open.pop() {
            let Some(node) = nodes.get_mut(&at) else {
                continue;
            };
            if node.closed || node.total.to_bits() != total {
                continue;
            }
            node.closed = true;
            let node = *node;
            if at.0 == end {
                let mut path = vec![at.0];
                let mut parent = node.parent;
                while let Some(p) = parent {
                    path.push(p.0);
                    parent = nodes.get(&p).and_then(|n| n.parent);
                }
                path.reverse();
                return Some(path);
            }
            let came_from = node.parent.map(|p| p.0);
            for edge in self.edges(self.poly(at.0)) {
                if Some(edge.to) == came_from {
                    continue;
                }
                let next = (edge.to, edge.side);
                let known = nodes.get(&next).copied();
                let pos = known.map_or((edge.left + edge.right) * 0.5, |n| n.pos);
                let mut cost = node.cost + node.pos.distance(pos);
                let total = if edge.to == end {
                    cost += pos.distance(to);
                    cost
                } else {
                    cost + pos.distance(to) * HEURISTIC_SCALE
                };
                if known.is_some_and(|n| total >= n.total) {
                    continue;
                }
                nodes.insert(
                    next,
                    Node {
                        pos,
                        cost,
                        total,
                        parent: Some(at),
                        closed: false,
                    },
                );
                open.push(key(total, next));
            }
        }
        None
    }

    /// The corners of the straightest line from `from` to `to` through the portals between
    /// the polygons of `path`, as Detour's string pulling finds them.
    fn funnel(&self, path: &[u32], from: Vec3, to: Vec3) -> Vec<Vec3> {
        let mut portals: Vec<(Vec3, Vec3)> = path
            .windows(2)
            .filter_map(|w| {
                self.edges(self.poly(w[0]))
                    .iter()
                    .find(|e| e.to == w[1])
                    .map(|e| (e.left, e.right))
            })
            .collect();
        portals.push((to, to));
        let mut out = vec![from];
        let (mut apex, mut left, mut right) = (from, from, from);
        let (mut li, mut ri) = (0, 0);
        let mut i = 0;
        while i < portals.len() {
            let (l, r) = portals[i];
            // An apex on a portal, as on the collinear portals of a sliver polygon, lines up
            // with both its ends: the route is through that portal already.
            if i + 1 < portals.len() && on_segment(apex, (l, r)) {
                i += 1;
                continue;
            }
            if area2(apex, right, r) <= 0.0 {
                if same(apex, right) || area2(apex, left, r) > 0.0 {
                    (right, ri) = (r, i);
                } else {
                    apex = left;
                    push(&mut out, apex);
                    (left, right, ri) = (apex, apex, li);
                    i = li + 1;
                    continue;
                }
            }
            if area2(apex, left, l) >= 0.0 {
                if same(apex, left) || area2(apex, right, l) < 0.0 {
                    (left, li) = (l, i);
                } else {
                    apex = right;
                    push(&mut out, apex);
                    (left, right, li) = (apex, apex, ri);
                    i = ri + 1;
                    continue;
                }
            }
            i += 1;
        }
        push(&mut out, to);
        out
    }
}

/// Appends a point unless it is the last one.
fn push(points: &mut Vec<Vec3>, p: Vec3) {
    if points.last().is_none_or(|&last| !same(last, p)) {
        points.push(p);
    }
}

fn same(a: Vec3, b: Vec3) -> bool {
    a.distance_squared(b) < SAME_POINT * SAME_POINT
}

/// Whether `p` lies within a millimeter of the segment from `a` to `b`, seen from above.
fn on_segment(p: Vec3, (a, b): (Vec3, Vec3)) -> bool {
    let (ab, ap) = (
        Vec3::new(b.x - a.x, 0.0, b.z - a.z),
        Vec3::new(p.x - a.x, 0.0, p.z - a.z),
    );
    let len2 = ab.length_squared();
    let t = if len2 > 0.0 {
        (ap.dot(ab) / len2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (ap - ab * t).length_squared() < 0.001 * 0.001
}

/// Twice the signed area of the triangle seen from above, as Detour's `dtTriArea2D`.
fn area2(a: Vec3, b: Vec3, c: Vec3) -> f32 {
    (c.x - a.x) * (b.z - a.z) - (b.x - a.x) * (c.z - a.z)
}

/// The point of a convex polygon nearest `p`, and whether `p` lies over or under it: then the
/// point straight above or below `p`, else the nearest point of its outline seen from above.
fn closest(corners: &[Vec3], p: Vec3) -> (Vec3, bool) {
    for i in 1..corners.len().saturating_sub(1) {
        if let Some(h) = height_in(p, corners[0], corners[i], corners[i + 1]) {
            return (Vec3::new(p.x, h, p.z), true);
        }
    }
    let mut best = (f32::INFINITY, p);
    for (i, &a) in corners.iter().enumerate() {
        let b = corners[(i + 1) % corners.len()];
        let ab = Vec3::new(b.x - a.x, 0.0, b.z - a.z);
        let ap = Vec3::new(p.x - a.x, 0.0, p.z - a.z);
        let len2 = ab.length_squared();
        let t = if len2 > 0.0 {
            (ap.dot(ab) / len2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let q = a.lerp(b, t);
        let d = (q.x - p.x).powi(2) + (q.z - p.z).powi(2);
        if d < best.0 {
            best = (d, q);
        }
    }
    (best.1, false)
}

/// The height of triangle `abc` straight above or below `p`, if `p` lies within it seen from
/// above, as Detour's `dtClosestHeightPointTriangle`.
fn height_in(p: Vec3, a: Vec3, b: Vec3, c: Vec3) -> Option<f32> {
    let (v0, v1, v2) = (c - a, b - a, p - a);
    let mut denom = v0.x * v1.z - v0.z * v1.x;
    if denom.abs() < 1e-6 {
        return None;
    }
    let mut u = v1.z * v2.x - v1.x * v2.z;
    let mut v = v0.x * v2.z - v0.z * v2.x;
    if denom < 0.0 {
        (denom, u, v) = (-denom, -u, -v);
    }
    (u >= 0.0 && v >= 0.0 && u + v <= denom).then(|| a.y + (v0.y * u + v1.y * v) / denom)
}

#[cfg(test)]
mod tests;
