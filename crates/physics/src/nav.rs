//! Navmesh tiles (ENG-PHYS, Navigation; ADR-0020): a tile's input, gathered on the main thread
//! from the static collision and water bodies; its build, a worker job through the Recast
//! wrapper crate; the navmesh of built tiles with its path and point queries; and path planning
//! and the crowd.

use std::collections::BTreeSet;
use std::fmt;
use std::hash::Hasher as _;

use mudwright_core::math::Vec3;
use mudwright_navigation as recast;
use parry3d::bounding_volume::Aabb;
use parry3d::shape::TypedShape;
use rapier3d::prelude as rp;
use twox_hash::XxHash3_64;

use crate::character::CharacterSettings;
use crate::layers::Layer;
use crate::shape::{vec3, vector};
use crate::water::SWIM_DEPTH;
use crate::world::PhysicsWorld;

/// The side of a navmesh tile, in meters.
pub const TILE_SIZE: f32 = 25.6;

/// The side of a navmesh cell, in meters.
pub const CELL_SIZE: f32 = 0.2;

/// The height of a navmesh cell, in meters: the default step height is a whole number of
/// them.
pub const CELL_HEIGHT: f32 = 0.05;

/// How far around its tile a build sees, in meters.
pub const TILE_BORDER: f32 = 1.0;

/// The most tiles the navmesh holds at once.
const MAX_TILES: u32 = 4096;

/// The search nodes of one path query.
const MAX_NODES: u16 = 8192;

/// How far a path's start and end are from their navmesh points at most, along each axis.
const PATH_EXTENTS: [f32; 3] = [2.0, 4.0, 2.0];

/// How far below the bottom of a water body's shape a floor still counts as its bed.
const BED_MARGIN: f32 = 0.1;

/// The heights a tile's input is gathered between.
const GATHER_HEIGHT: f32 = 10_000.0;

/// Subdivisions of a sphere or capsule around its axis and along it.
const ROUND_SUBDIVISIONS: (u32, u32) = (16, 8);

/// The most changed rectangles kept between two drains; more merge into one.
const MAX_CHANGES: usize = 1024;

mod crowd;
mod doors;
mod links;
mod routes;
mod tiles;

pub use crowd::{ARRIVAL_DISTANCE, NavState, PLANS_PER_TICK};
pub use doors::{DOOR_LOOKAHEAD, Doorway};
pub use links::{LINK_REACH, LinkCrossing, NavLink};
pub use routes::{RouteGraph, RouteTileCache};
pub use tiles::{DROP_MARGIN, Invoker, MAX_TILE_JOBS, NAV_SLICE, NavTiles, TileBuild};

/// A navmesh tile's place in the grid of tiles: tile (x, z) covers x × [`TILE_SIZE`] to
/// (x + 1) × [`TILE_SIZE`] along X, and likewise along Z.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub struct TileCoord {
    /// The column, along X.
    pub x: i32,
    /// The row, along Z.
    pub z: i32,
}

impl TileCoord {
    /// The tile that holds `point`.
    pub fn containing(point: Vec3) -> TileCoord {
        TileCoord {
            x: (point.x / TILE_SIZE).floor() as i32,
            z: (point.z / TILE_SIZE).floor() as i32,
        }
    }

    /// The tile's corner of lowest X and Z, at height 0.
    pub fn origin(self) -> Vec3 {
        Vec3::new(self.x as f32 * TILE_SIZE, 0.0, self.z as f32 * TILE_SIZE)
    }

    /// The tiles whose area and border overlap the box from `min` to `max` seen from above:
    /// those whose builds see what lies in it.
    pub fn under(min: Vec3, max: Vec3) -> impl Iterator<Item = TileCoord> {
        let lo = TileCoord::containing(min - Vec3::new(TILE_BORDER, 0.0, TILE_BORDER));
        let hi = TileCoord::containing(max + Vec3::new(TILE_BORDER, 0.0, TILE_BORDER));
        (lo.x..=hi.x).flat_map(move |x| (lo.z..=hi.z).map(move |z| TileCoord { x, z }))
    }

    /// The tile's rectangle grown by `margin` on each side, as (min x, min z, max x, max z).
    fn rect(self, margin: f32) -> [f32; 4] {
        let o = self.origin();
        [
            o.x - margin,
            o.z - margin,
            o.x + TILE_SIZE + margin,
            o.z + TILE_SIZE + margin,
        ]
    }
}

/// The navigation agent the navmesh is built for: the game's default character
/// (ENG-PHYS, Navmesh tiles).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct NavAgent {
    /// Capsule radius, in meters.
    pub radius: f32,
    /// Standing capsule height, in meters.
    pub height: f32,
    /// The highest step it climbs, in meters.
    pub step_height: f32,
    /// The steepest walkable slope, in radians.
    pub max_slope: f32,
}

impl NavAgent {
    /// The agent of a character with `settings`.
    pub fn of(settings: &CharacterSettings) -> NavAgent {
        NavAgent {
            radius: settings.radius,
            height: settings.height,
            step_height: settings.step_height,
            max_slope: settings.max_slope,
        }
    }
}

impl Default for NavAgent {
    fn default() -> Self {
        NavAgent::of(&CharacterSettings::default())
    }
}

/// Why a tile couldn't be built or added.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct NavError(String);

impl fmt::Display for NavError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for NavError {}

/// A wrapper error as the crate's own, so no wrapper type reaches the public API, not even
/// through a trait impl (ENG-PHYS-001).
fn nav_error(e: recast::Error) -> NavError {
    NavError(e.to_string())
}

/// A collider's shape where it is: a shared pointer, never a copy.
struct Part {
    pose: rp::Pose,
    shape: rp::SharedShape,
}

/// The owned input of one tile build (ENG-PHYS, Tile inputs and staleness): the static
/// colliders, water bodies, and doorways that overlap the tile and its border, and the
/// navigation links that start in it.
pub struct TileInput {
    coord: TileCoord,
    agent: NavAgent,
    solids: Vec<Part>,
    waters: Vec<(Part, f32)>,
    doors: Vec<recast::Volume>,
    links: Vec<recast::Link>,
}

impl fmt::Debug for TileInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TileInput")
            .field("coord", &self.coord)
            .field("solids", &self.solids.len())
            .field("waters", &self.waters.len())
            .field("doors", &self.doors.len())
            .field("links", &self.links.len())
            .finish()
    }
}

/// A built tile, ready to be added to the navmesh in frame step 2.
pub struct NavTile {
    coord: TileCoord,
    data: Option<recast::TileData>,
}

impl fmt::Debug for NavTile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NavTile")
            .field("coord", &self.coord)
            .field(
                "bytes",
                &self.data.as_ref().map_or(0, recast::TileData::len),
            )
            .finish()
    }
}

impl NavTile {
    /// The tile's place.
    pub fn coord(&self) -> TileCoord {
        self.coord
    }

    /// Whether nothing in the tile is walkable.
    pub fn is_empty(&self) -> bool {
        self.data.is_none()
    }
}

/// A planned path.
#[derive(Clone, PartialEq, Debug)]
pub struct NavPath {
    /// Its corners: the first on the navmesh at the start, the last at the end, or at the
    /// reachable point closest to it.
    pub points: Vec<Vec3>,
    /// Whether it reaches the end.
    pub complete: bool,
}

/// The navmesh of built tiles, created with the first tile or crowd agent, where tile inputs
/// changed since the last drain, the crowd, the doors, and the navigation links.
#[derive(Default)]
pub(crate) struct Navmesh {
    mesh: Option<recast::NavMesh>,
    built: BTreeSet<TileCoord>,
    /// Rectangles seen from above, as (min x, min z, max x, max z).
    changed: Vec<[f32; 4]>,
    crowd: crowd::Crowd,
    doors: doors::NavDoors,
    links: links::NavLinks,
}

/// The navmesh in `mesh`, created empty if there is none yet.
fn mesh_or_new(mesh: &mut Option<recast::NavMesh>) -> Result<&mut recast::NavMesh, NavError> {
    match mesh {
        Some(mesh) => Ok(mesh),
        None => Ok(mesh.insert(
            recast::NavMesh::new([0.0; 3], TILE_SIZE, MAX_TILES, MAX_NODES).map_err(nav_error)?,
        )),
    }
}

impl TileInput {
    /// The tile it builds.
    pub fn coord(&self) -> TileCoord {
        self.coord
    }

    /// Builds the tile. A build takes milliseconds to tens of them, so it runs as a worker job,
    /// never on the main thread (ENG-PHYS, Tile jobs and the worker pool).
    pub fn build(self) -> Result<NavTile, NavError> {
        let args = self.args();
        self.build_with(args.as_ref())
    }

    /// What the generator takes for this tile: its settings, its triangles, and the deep
    /// water that leaves it; `None` if no triangle reaches the tile.
    fn args(&self) -> Option<BuildArgs> {
        let rect = self.coord.rect(TILE_BORDER);
        let mut geometry = Geometry::within(rect);
        for part in &self.solids {
            geometry.add(&part.pose, &part.shape);
        }
        let (low, high) = geometry.height_range()?;
        let deep: Vec<recast::Volume> = self
            .waters
            .iter()
            .filter_map(|(part, surface)| deep_water(part, *surface, &self.agent))
            .collect();
        let o = self.coord.origin();
        let agent = self.agent;
        let config = recast::TileConfig {
            tile_x: self.coord.x,
            tile_z: self.coord.z,
            bmin: [o.x, low, o.z],
            bmax: [o.x + TILE_SIZE, high, o.z + TILE_SIZE],
            cell_size: CELL_SIZE,
            cell_height: CELL_HEIGHT,
            border_cells: (TILE_BORDER / CELL_SIZE).round() as i32,
            agent_height: agent.height,
            agent_radius: agent.radius,
            agent_climb: agent.step_height,
            agent_max_slope_deg: agent.max_slope.to_degrees(),
            max_edge_len: 12.0,
            max_simplification_error: 1.3,
            min_region_area: 64,
            merge_region_area: 400,
            detail_sample_dist: CELL_SIZE * 6.0,
            detail_sample_max_error: CELL_HEIGHT,
        };
        Some(BuildArgs {
            config,
            geometry,
            deep,
        })
    }

    /// The build with `args`, as [`TileInput::args`] gave them.
    fn build_with(&self, args: Option<&BuildArgs>) -> Result<NavTile, NavError> {
        let Some(args) = args else {
            return Ok(NavTile {
                coord: self.coord,
                data: None,
            });
        };
        let data = recast::build_tile(
            &args.config,
            &args.geometry.vertices,
            &args.geometry.triangles,
            &args.deep,
            &self.doors,
            &self.links,
        )
        .map_err(nav_error)?;
        Ok(NavTile {
            coord: self.coord,
            data,
        })
    }

    /// The key of a build with `args`: a hash of everything the generator takes, so two
    /// builds with the same key give the same tile (ENG-PHYS, Route graph).
    fn key(&self, args: Option<&BuildArgs>) -> u64 {
        let mut h = XxHash3_64::new();
        h.write(format!("{:?}|{:?}|{:?}", self.coord, self.doors, self.links).as_bytes());
        if let Some(args) = args {
            h.write(format!("|{:?}|{:?}|", args.config, args.deep).as_bytes());
            for v in args.geometry.vertices.iter().flatten() {
                h.write(&v.to_bits().to_le_bytes());
            }
            h.write(&[0xff]);
            for i in args.geometry.triangles.iter().flatten() {
                h.write(&i.to_le_bytes());
            }
        }
        h.finish()
    }
}

/// What the generator takes for one tile beside its doorways and links.
struct BuildArgs {
    config: recast::TileConfig,
    geometry: Geometry,
    deep: Vec<recast::Volume>,
}

impl PhysicsWorld {
    /// Gathers the input of tile `coord` for `agent`: every static collider that characters
    /// collide with and every water body that overlaps the tile and its border, by shared
    /// pointers to their shapes, every doorway there, and every navigation link that starts
    /// in the tile. Characters, loose objects, doors' colliders, moving platforms, and
    /// triggers are left out (ENG-PHYS, Navmesh tiles).
    pub fn tile_input(&self, coord: TileCoord, agent: NavAgent) -> TileInput {
        let [x0, z0, x1, z1] = coord.rect(TILE_BORDER);
        let aabb = Aabb::new(
            rp::Vector::new(x0, -GATHER_HEIGHT, z0),
            rp::Vector::new(x1, GATHER_HEIGHT, z1),
        );
        let query = self
            .rapier
            .query_pipeline_with_filter(rp::QueryFilter::only_fixed());
        let mut found: Vec<_> = query.intersect_aabb_conservative(aabb).collect();
        found.sort_by_key(|(h, _)| h.into_raw_parts());
        let mut input = TileInput {
            coord,
            agent,
            solids: Vec::new(),
            waters: Vec::new(),
            doors: self
                .navmesh
                .doors
                .doorways_in(coord.rect(TILE_BORDER))
                .map(|d| d.volume(agent.step_height))
                .collect(),
            links: self.navmesh.links.starting_in(coord),
        };
        for (_, collider) in found {
            // A held or capped loose object is fixed too, but no input.
            let Some(parent) = collider.parent().filter(|&p| self.is_nav_input(p)) else {
                continue;
            };
            let part = Part {
                pose: *collider.position(),
                shape: collider.shared_shape().clone(),
            };
            if let Some(&surface) = self.waters.get(&parent) {
                input.waters.push((part, surface));
            } else if self.is_solid_input(collider) {
                input.solids.push(part);
            }
        }
        input
    }

    /// Whether a body is an input of tile builds: a static body with a collider that
    /// characters collide with, or a water body. Frozen loose objects, characters, doors, and
    /// moving platforms aren't.
    pub(crate) fn is_nav_input(&self, handle: rp::RigidBodyHandle) -> bool {
        if self.loose.contains_key(&handle)
            || self.platforms.contains_key(&handle)
            || self.characters.contains_key(&handle)
        {
            return false;
        }
        let Some(body) = self.rapier.bodies.get(handle).filter(|b| b.is_fixed()) else {
            return false;
        };
        self.waters.contains_key(&handle)
            || body.colliders().iter().any(|&c| {
                self.rapier
                    .colliders
                    .get(c)
                    .is_some_and(|c| self.is_solid_input(c))
            })
    }

    fn is_solid_input(&self, collider: &rp::Collider) -> bool {
        !collider.is_sensor()
            && collider.user_data < 32
            && self.layers.collision_mask(Layer::CHARACTER).0 & (1u32 << collider.user_data as u32)
                != 0
    }

    /// Records that the inputs of the tiles under a body changed, if it is a tile input:
    /// called after a body appears or moves, and before it moves or goes.
    pub(crate) fn note_nav_change(&mut self, handle: rp::RigidBodyHandle) {
        if !self.is_nav_input(handle) {
            return;
        }
        let Some(body) = self.rapier.bodies.get(handle) else {
            return;
        };
        let mut rect: Option<[f32; 4]> = None;
        for c in body
            .colliders()
            .iter()
            .filter_map(|&c| self.rapier.colliders.get(c))
        {
            let aabb = c.compute_aabb();
            let r = [aabb.mins.x, aabb.mins.z, aabb.maxs.x, aabb.maxs.z];
            rect = Some(rect.map_or(r, |u| union(u, r)));
        }
        if let Some(rect) = rect {
            self.note_nav_rect(rect);
        }
    }

    /// Records that the inputs of the tiles under a rectangle seen from above changed.
    pub(crate) fn note_nav_rect(&mut self, rect: [f32; 4]) {
        let changed = &mut self.navmesh.changed;
        if changed.len() >= MAX_CHANGES {
            // Too many to keep apart: one rectangle holds them all, which may rebuild more.
            let all = changed.drain(..).fold(rect, union);
            changed.push(all);
        } else {
            changed.push(rect);
        }
    }

    /// The rectangles, seen from above, where tile inputs changed since the last call.
    pub(crate) fn take_nav_changes(&mut self) -> Vec<[f32; 4]> {
        std::mem::take(&mut self.navmesh.changed)
    }

    /// Adds a built tile to the navmesh, replacing the one at its place. Paths through the
    /// tile it replaces, and paths waiting for it, are planned again in the next P2.
    pub fn insert_tile(&mut self, tile: NavTile) -> Result<(), NavError> {
        let nav = &mut self.navmesh;
        let coord = tile.coord;
        match tile.data {
            Some(data) => {
                mesh_or_new(&mut nav.mesh)?
                    .add_tile(data)
                    .map_err(nav_error)?;
            }
            None => {
                if let Some(mesh) = &mut nav.mesh {
                    mesh.remove_tile(coord.x, coord.z);
                }
            }
        }
        nav.built.insert(coord);
        nav.crowd.tile_changed(coord);
        self.refresh_doors(coord);
        Ok(())
    }

    /// Drops a tile from the navmesh; false if it wasn't built.
    pub fn remove_tile(&mut self, coord: TileCoord) -> bool {
        let nav = &mut self.navmesh;
        if let Some(mesh) = &mut nav.mesh {
            mesh.remove_tile(coord.x, coord.z);
        }
        nav.crowd.tile_changed(coord);
        let removed = nav.built.remove(&coord);
        self.refresh_doors(coord);
        removed
    }

    /// Whether tile `coord` is built, walkable or not.
    pub fn has_tile(&self, coord: TileCoord) -> bool {
        self.navmesh.built.contains(&coord)
    }

    /// The built tiles, in order.
    pub fn tiles(&self) -> impl Iterator<Item = TileCoord> + '_ {
        self.navmesh.built.iter().copied()
    }

    /// A path over the navmesh from `from` toward `to`, each within 2 m horizontally and 4 m
    /// vertically of the navmesh; `None` if either isn't.
    pub fn find_path(&mut self, from: Vec3, to: Vec3) -> Option<NavPath> {
        let mesh = self.navmesh.mesh.as_mut()?;
        let path = mesh.find_path(from.to_array(), to.to_array(), PATH_EXTENTS)?;
        Some(NavPath {
            points: path.points.into_iter().map(Vec3::from_array).collect(),
            complete: path.complete,
        })
    }

    /// For each navmesh polygon at most `reach` away from `point` along each axis, its point
    /// nearest `point`.
    pub(crate) fn closest_navmesh_points(&mut self, point: Vec3, reach: Vec3) -> Vec<Vec3> {
        let Some(mesh) = self.navmesh.mesh.as_mut() else {
            return Vec::new();
        };
        mesh.closest_points(point.to_array(), reach.to_array())
            .into_iter()
            .map(Vec3::from_array)
            .collect()
    }

    /// The navmesh point nearest `point`, at most `reach` away from it along each axis.
    pub fn nearest_navmesh_point(&mut self, point: Vec3, reach: Vec3) -> Option<Vec3> {
        let mesh = self.navmesh.mesh.as_mut()?;
        mesh.nearest_point(point.to_array(), reach.to_array())
            .map(Vec3::from_array)
    }
}

/// The smallest rectangle holding both.
fn union(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [
        a[0].min(b[0]),
        a[1].min(b[1]),
        a[2].max(b[2]),
        a[3].max(b[3]),
    ]
}

/// Whether two rectangles seen from above overlap or touch.
fn overlaps(a: [f32; 4], b: [f32; 4]) -> bool {
    a[0] <= b[2] && b[0] <= a[2] && a[1] <= b[3] && b[1] <= a[3]
}

/// The deep part of a water body's part: where the floor lies deeper below the surface than
/// the agent's swim depth (ENG-PHYS, Deep water).
fn deep_water(part: &Part, surface: f32, agent: &NavAgent) -> Option<recast::Volume> {
    let mut geometry = Geometry::within([f32::MIN, f32::MIN, f32::MAX, f32::MAX]);
    geometry.add(&part.pose, &part.shape);
    let (bottom, top) = geometry.height_range()?;
    let deepest_floor = surface.min(top) - SWIM_DEPTH * agent.height;
    if deepest_floor < bottom - BED_MARGIN {
        return None;
    }
    let outline = hull_2d(geometry.vertices.iter().map(|v| [v[0], v[2]]).collect());
    (outline.len() >= 3).then_some(recast::Volume {
        outline,
        min_y: bottom - BED_MARGIN,
        max_y: deepest_floor,
    })
}

/// The convex hull of points in a plane, counterclockwise (Andrew's monotone chain).
fn hull_2d(mut points: Vec<[f32; 2]>) -> Vec<[f32; 2]> {
    points.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
    points.dedup();
    if points.len() < 3 {
        return points;
    }
    let cross = |o: [f32; 2], a: [f32; 2], b: [f32; 2]| {
        (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0])
    };
    let mut hull: Vec<[f32; 2]> = Vec::with_capacity(points.len() * 2);
    for pass in [points.clone(), points.into_iter().rev().collect()] {
        let start = hull.len();
        for p in pass {
            while hull.len() >= start + 2
                && cross(hull[hull.len() - 2], hull[hull.len() - 1], p) <= 0.0
            {
                hull.pop();
            }
            hull.push(p);
        }
        hull.pop();
    }
    hull
}

/// Triangles in region space that may touch an XZ rectangle.
struct Geometry {
    rect: [f32; 4],
    vertices: Vec<[f32; 3]>,
    triangles: Vec<[u32; 3]>,
}

impl Geometry {
    fn within(rect: [f32; 4]) -> Geometry {
        Geometry {
            rect,
            vertices: Vec::new(),
            triangles: Vec::new(),
        }
    }

    /// The lowest and highest height of the kept triangles.
    fn height_range(&self) -> Option<(f32, f32)> {
        let mut ys = self
            .triangles
            .iter()
            .flatten()
            .map(|&i| self.vertices[i as usize][1]);
        let first = ys.next()?;
        Some(ys.fold((first, first), |(lo, hi), y| (lo.min(y), hi.max(y))))
    }

    /// Adds `shape`'s surface at `pose`.
    fn add(&mut self, pose: &rp::Pose, shape: &rp::SharedShape) {
        let (ntheta, nphi) = ROUND_SUBDIVISIONS;
        match shape.as_typed_shape() {
            TypedShape::Ball(s) => self.add_mesh(pose, &s.to_trimesh(ntheta, nphi)),
            TypedShape::Cuboid(s) => self.add_mesh(pose, &s.to_trimesh()),
            TypedShape::Capsule(s) => self.add_mesh(pose, &s.to_trimesh(ntheta, nphi)),
            TypedShape::ConvexPolyhedron(s) => self.add_mesh(pose, &s.to_trimesh()),
            TypedShape::TriMesh(s) => self.add_triangles(pose, s.vertices(), s.indices()),
            TypedShape::HeightField(s) => {
                let local = self.local_rect(pose);
                s.map_elements_in_local_aabb(&local, &mut |_, t| {
                    let base = self.vertices.len() as u32;
                    for p in [t.a, t.b, t.c] {
                        self.vertices.push(vec3(pose.transform_point(p)).to_array());
                    }
                    self.keep([base, base + 1, base + 2]);
                });
            }
            TypedShape::Compound(s) => {
                for (sub, shape) in s.shapes() {
                    self.add(&(*pose * *sub), shape);
                }
            }
            // The crate's shapes never become any other kind (crate::shape).
            _ => {}
        }
    }

    fn add_mesh(
        &mut self,
        pose: &rp::Pose,
        (vertices, triangles): &(Vec<rp::Vector>, Vec<[u32; 3]>),
    ) {
        self.add_triangles(pose, vertices, triangles);
    }

    fn add_triangles(&mut self, pose: &rp::Pose, vertices: &[rp::Vector], triangles: &[[u32; 3]]) {
        let base = self.vertices.len() as u32;
        self.vertices.extend(
            vertices
                .iter()
                .map(|p| vec3(pose.transform_point(*p)).to_array()),
        );
        for t in triangles {
            self.keep([base + t[0], base + t[1], base + t[2]]);
        }
    }

    /// Keeps a triangle of added vertices if its bounds touch the rectangle.
    fn keep(&mut self, t: [u32; 3]) {
        let [a, b, c] = t.map(|i| self.vertices[i as usize]);
        let [x0, z0, x1, z1] = self.rect;
        let outside = a[0].max(b[0]).max(c[0]) < x0
            || a[0].min(b[0]).min(c[0]) > x1
            || a[2].max(b[2]).max(c[2]) < z0
            || a[2].min(b[2]).min(c[2]) > z1;
        if !outside {
            self.triangles.push(t);
        }
    }

    /// The rectangle, at every height, as a box in the space of a shape at `pose`.
    fn local_rect(&self, pose: &rp::Pose) -> Aabb {
        let [x0, z0, x1, z1] = self.rect;
        let inverse = pose.inverse();
        let mut lo = Vec3::splat(f32::MAX);
        let mut hi = Vec3::splat(f32::MIN);
        for x in [x0, x1] {
            for y in [-GATHER_HEIGHT, GATHER_HEIGHT] {
                for z in [z0, z1] {
                    let p = vec3(inverse.transform_point(vector(Vec3::new(x, y, z))));
                    lo = lo.min(p);
                    hi = hi.max(p);
                }
            }
        }
        Aabb::new(vector(lo), vector(hi))
    }
}

#[cfg(test)]
mod tests;
