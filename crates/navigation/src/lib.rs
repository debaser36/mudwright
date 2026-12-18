//! The navigation crate, the Recast and Detour wrapper (ADR-0020; ENG-PHYS, Navigation): it
//! builds one navmesh tile from triangles, holds the tiled navmesh, answers path and point
//! queries, and steers crowd agents along their paths with DetourCrowd's corridors and
//! velocity sampling. It is the only user of the vendored C++ sources (ENG-ARCH-012), and its types
//! never appear in the physics crate's public API (ENG-PHYS-001).
//!
//! Coordinates are Recast's: y is up, tiles are counted along x and z.

#![forbid(clippy::unwrap_used, clippy::expect_used)]

use std::ffi::{c_int, c_uchar, c_uint};
use std::fmt;
use std::ptr::NonNull;

/// The settings of one tile build, in meters and degrees: a `#[repr(C)]` mirror of the shim's
/// `MwTileConfig`.
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct TileConfig {
    /// The tile's column along x.
    pub tile_x: i32,
    /// The tile's row along z.
    pub tile_z: i32,
    /// The tile's lower corner, without its border; y is the lowest height the build sees.
    pub bmin: [f32; 3],
    /// The tile's upper corner, without its border; y is the highest height the build sees.
    pub bmax: [f32; 3],
    /// The side of a cell in the xz plane.
    pub cell_size: f32,
    /// The height of a cell.
    pub cell_height: f32,
    /// The border around the tile that the build also sees, in cells.
    pub border_cells: i32,
    /// The agent's height.
    pub agent_height: f32,
    /// The agent's radius.
    pub agent_radius: f32,
    /// The highest step the agent climbs.
    pub agent_climb: f32,
    /// The steepest slope the agent walks, in degrees.
    pub agent_max_slope_deg: f32,
    /// The longest polygon edge along the navmesh's outline.
    pub max_edge_len: f32,
    /// How far an outline may stray from the cells it simplifies, in meters.
    pub max_simplification_error: f32,
    /// Regions smaller than this many cells are dropped.
    pub min_region_area: i32,
    /// Regions smaller than this many cells are merged into a neighbor.
    pub merge_region_area: i32,
    /// The spacing of the height samples on the polygons' surface; 0 for none.
    pub detail_sample_dist: f32,
    /// How far the polygons' surface may stray from the cells' heights.
    pub detail_sample_max_error: f32,
}

/// A convex polygon in the xz plane, between two heights, whose floors leave the navmesh.
#[derive(Clone, PartialEq, Debug)]
pub struct Volume {
    /// The polygon's corners, as (x, z), in either winding.
    pub outline: Vec<[f32; 2]>,
    /// The lowest floor it removes.
    pub min_y: f32,
    /// The highest floor it removes.
    pub max_y: f32,
}

/// A navigation link: a connection from `start` to `end` that the build can't infer, such as
/// a jump down from a ledge. The tile that holds `start` keeps it, and each end joins the
/// navmesh polygon nearest it once that polygon's tile is in the navmesh.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Link {
    /// Where it starts.
    pub start: [f32; 3],
    /// Where it ends.
    pub end: [f32; 3],
    /// How far horizontally an end may lie from the navmesh and still join it; vertically,
    /// the agent's climb.
    pub reach: f32,
    /// Whether it may be crossed from `end` to `start` too.
    pub bidirectional: bool,
    /// What [`NavMesh::agent_link`] names it by.
    pub id: u32,
}

/// Why a build or a navmesh operation failed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Error {
    /// The input is malformed, with what is wrong.
    Input(&'static str),
    /// An allocation failed.
    OutOfMemory,
    /// A step of the tile build failed, with its name.
    Build(&'static str),
    /// The tile has more vertices than a tile can index.
    TooManyVertices,
    /// The navmesh refused a tile.
    NavMesh,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Input(why) => write!(f, "invalid navmesh input: {why}"),
            Error::OutOfMemory => write!(f, "out of memory building a navmesh tile"),
            Error::Build(step) => write!(f, "navmesh tile build failed at {step}"),
            Error::TooManyVertices => write!(f, "a navmesh tile has more than 65,534 vertices"),
            Error::NavMesh => write!(f, "the navmesh refused a tile"),
        }
    }
}

impl std::error::Error for Error {}

/// A built tile's Detour data: owned bytes, freed when dropped unless a navmesh took them.
pub struct TileData {
    ptr: NonNull<c_uchar>,
    len: c_int,
}

// SAFETY: the data is a plain byte buffer owned by this value alone; Detour keeps no reference
// to it until a navmesh takes it, so it may move to and be dropped on any thread.
unsafe impl Send for TileData {}

impl TileData {
    /// The size of the data, in bytes.
    pub fn len(&self) -> usize {
        self.len as usize
    }

    /// Whether the data is empty; never true for a built tile.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The data's bytes, which a navmesh can take again through [`TileData::from_bytes`]
    /// while no navmesh has taken this copy.
    pub fn bytes(&self) -> &[u8] {
        // SAFETY: the pointer is Detour's allocation of `len` bytes, owned by this value and
        // unchanged until a navmesh takes it, which consumes the value.
        unsafe { std::slice::from_raw_parts(self.ptr.as_ptr(), self.len()) }
    }

    /// A copy of tile data's bytes, as [`TileData::bytes`] gave them, in Detour's
    /// allocator.
    pub fn from_bytes(bytes: &[u8]) -> Result<TileData, Error> {
        let len = c_int::try_from(bytes.len()).map_err(|_| Error::Input("too much tile data"))?;
        if len == 0 {
            return Err(Error::Input("empty tile data"));
        }
        // SAFETY: `bytes` holds `len` readable bytes; the shim copies them and keeps no
        // reference to them.
        let ptr = unsafe { ffi::mw_copy_tile_data(bytes.as_ptr(), len) };
        NonNull::new(ptr)
            .map(|ptr| TileData { ptr, len })
            .ok_or(Error::OutOfMemory)
    }
}

impl fmt::Debug for TileData {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "TileData({} bytes)", self.len)
    }
}

impl Drop for TileData {
    fn drop(&mut self) {
        // SAFETY: the pointer came from Detour's allocator in mw_build_tile, and no navmesh
        // took it, so this value is its only owner.
        unsafe { ffi::mw_free_tile_data(self.ptr.as_ptr()) }
    }
}

/// Builds one tile from triangles in region space; `None` if nothing in it is walkable.
/// Triangles outside the tile and its border are ignored. Floors in an `excluded` volume
/// leave the navmesh; those in a `doors` volume get doorway polygons of their own, which
/// [`NavMesh::door_polys`] finds. The tile keeps the `links` that start in it.
pub fn build_tile(
    config: &TileConfig,
    vertices: &[[f32; 3]],
    triangles: &[[u32; 3]],
    excluded: &[Volume],
    doors: &[Volume],
    links: &[Link],
) -> Result<Option<TileData>, Error> {
    let nverts = c_int::try_from(vertices.len()).map_err(|_| Error::Input("too many vertices"))?;
    let ntris = c_int::try_from(triangles.len()).map_err(|_| Error::Input("too many triangles"))?;
    if triangles
        .iter()
        .flatten()
        .any(|&i| i as usize >= vertices.len())
    {
        return Err(Error::Input("a triangle names a missing vertex"));
    }
    if excluded.iter().chain(doors).any(|v| v.outline.len() < 3) {
        return Err(Error::Input("a volume has fewer than 3 corners"));
    }
    let tris: Vec<c_int> = triangles.iter().flatten().map(|&i| i as c_int).collect();
    let volumes = ffi_volumes(excluded)?;
    let doors = ffi_volumes(doors)?;
    let nlinks = c_int::try_from(links.len()).map_err(|_| Error::Input("too many links"))?;
    let links: Vec<ffi::MwLink> = links
        .iter()
        .map(|l| ffi::MwLink {
            start: l.start,
            end: l.end,
            reach: l.reach,
            bidirectional: c_int::from(l.bidirectional),
            id: l.id,
        })
        .collect();
    let mut data: *mut c_uchar = std::ptr::null_mut();
    let mut size: c_int = 0;
    // SAFETY: every pointer is valid for the counts passed with it: `vertices` holds `nverts`
    // triples, `tris` 3 × `ntris` indices, all below `nverts` (checked above), and each volume
    // `count` (x, z) pairs, borrowed from `excluded` or `doors` for the call, and `links`
    // holds `nlinks` links. The shim writes only `data` and `size`.
    let code = unsafe {
        ffi::mw_build_tile(
            config,
            vertices.as_ptr().cast(),
            nverts,
            tris.as_ptr(),
            ntris,
            volumes.as_ptr(),
            volumes.len() as c_int,
            doors.as_ptr(),
            doors.len() as c_int,
            links.as_ptr(),
            nlinks,
            &mut data,
            &mut size,
        )
    };
    match code {
        ffi::MW_OK => NonNull::new(data)
            .map(|ptr| Some(TileData { ptr, len: size }))
            .ok_or(Error::OutOfMemory),
        ffi::MW_EMPTY => Ok(None),
        code => Err(error(code)),
    }
}

/// The shim's view of volumes, borrowing their outlines.
fn ffi_volumes(volumes: &[Volume]) -> Result<Vec<ffi::MwVolume>, Error> {
    c_int::try_from(volumes.len()).map_err(|_| Error::Input("too many volumes"))?;
    volumes
        .iter()
        .map(|v| {
            Ok(ffi::MwVolume {
                xz: v.outline.as_ptr().cast(),
                count: c_int::try_from(v.outline.len())
                    .map_err(|_| Error::Input("a volume has too many corners"))?,
                min_y: v.min_y,
                max_y: v.max_y,
            })
        })
        .collect()
}

/// A polygon of a navmesh. It names a polygon of one build of its tile: once the tile is
/// replaced or removed, it names nothing.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub struct PolyRef(u64);

/// A path's corners, from the navmesh point nearest its start.
#[derive(Clone, PartialEq, Debug)]
pub struct Path {
    /// The corners, the first at the start and the last at the end or at the reachable point
    /// closest to it.
    pub points: Vec<[f32; 3]>,
    /// Whether the path reaches the end.
    pub complete: bool,
}

/// A crowd agent's place in its navmesh.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct AgentSlot(c_int);

/// An agent crossing a navigation link.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Crossing {
    /// The link's id.
    pub id: u32,
    /// Where the link starts, in the direction crossed, on the navmesh.
    pub from: [f32; 3],
    /// Where it ends, in the direction crossed, on the navmesh.
    pub to: [f32; 3],
}

/// An agent's planned path.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Plan {
    /// Where the path ends: at the target, or at the reachable point closest to it.
    pub end: [f32; 3],
    /// Whether the path reaches the target.
    pub complete: bool,
}

/// The crowd's avoidance settings: a `#[repr(C)]` mirror of the shim's `MwAvoidance`, with
/// DetourCrowd's sampling parameters.
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Avoidance {
    /// The fastest an agent's velocity changes, in m/s².
    pub max_acceleration: f32,
    /// How far the sampling pattern leans toward the desired velocity, 0 to 1.
    pub vel_bias: f32,
    /// The weight of straying from the desired velocity.
    pub weight_desired: f32,
    /// The weight of straying from the current velocity.
    pub weight_current: f32,
    /// The weight of passing an obstacle on the wrong side.
    pub weight_side: f32,
    /// The weight of an early time of impact.
    pub weight_impact: f32,
    /// How far ahead collisions count, in seconds.
    pub horizon: f32,
    /// Sample directions per ring.
    pub divisions: i32,
    /// Sample rings.
    pub rings: i32,
    /// Refinement passes.
    pub depth: i32,
}

/// A polygon of a tile, as [`NavMesh::tile_graph`] gives it.
#[derive(Clone, PartialEq, Debug)]
pub struct GraphPoly {
    /// The polygon.
    pub poly: PolyRef,
    /// Its corners; a navigation link's are its start and end.
    pub verts: Vec<[f32; 3]>,
    /// Whether it is a navigation link.
    pub link: bool,
}

/// A link from a polygon to a neighbor it may be crossed to, as [`NavMesh::tile_graph`]
/// gives it.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct GraphEdge {
    /// The polygon.
    pub from: PolyRef,
    /// The neighbor.
    pub to: PolyRef,
    /// The left end of the portal between them, as seen from `from`; both ends are a link's
    /// end where either polygon is a link.
    pub left: [f32; 3],
    /// The right end of the portal.
    pub right: [f32; 3],
    /// The side of the tile the link crosses to, of four; 0 for a link within the tile.
    /// Detour's path search keeps one node per polygon and side.
    pub side: u8,
}

/// A tile's polygons and their links.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct TileGraph {
    /// The polygons, in the tile's order.
    pub polys: Vec<GraphPoly>,
    /// The links, by polygon in the tile's order.
    pub edges: Vec<GraphEdge>,
}

/// Receives one polygon from mw_navmesh_tile_graph.
extern "C" fn graph_poly(
    ctx: *mut std::ffi::c_void,
    poly: u64,
    verts: *const std::ffi::c_float,
    nverts: c_int,
    link: c_int,
) {
    // SAFETY: `ctx` is the `TileGraph` that NavMesh::tile_graph lent the shim for this call,
    // and `verts` holds `nverts` triples of floats.
    let (graph, verts) = unsafe {
        (
            &mut *ctx.cast::<TileGraph>(),
            std::slice::from_raw_parts(verts.cast::<[f32; 3]>(), nverts.max(0) as usize),
        )
    };
    graph.polys.push(GraphPoly {
        poly: PolyRef(poly),
        verts: verts.to_vec(),
        link: link != 0,
    });
}

/// Receives one link from mw_navmesh_tile_graph.
extern "C" fn graph_edge(
    ctx: *mut std::ffi::c_void,
    from: u64,
    to: u64,
    left: *const std::ffi::c_float,
    right: *const std::ffi::c_float,
    side: c_int,
) {
    // SAFETY: `ctx` is the `TileGraph` that NavMesh::tile_graph lent the shim for this call,
    // and `left` and `right` are three floats each.
    let (graph, left, right) = unsafe {
        (
            &mut *ctx.cast::<TileGraph>(),
            *left.cast::<[f32; 3]>(),
            *right.cast::<[f32; 3]>(),
        )
    };
    graph.edges.push(GraphEdge {
        from: PolyRef(from),
        to: PolyRef(to),
        left,
        right,
        side: u8::try_from(side).unwrap_or(0),
    });
}

/// The most polygons a path crosses; a longer one ends at the last of them, incomplete.
pub const MAX_PATH_POLYS: usize = 4096;

/// The most corners a path has.
pub const MAX_PATH_POINTS: usize = 1024;

/// The most polygons one [`NavMesh::closest_points`] looks at.
pub const MAX_NEAR_POLYS: usize = 1024;

/// The most doorway polygons one [`NavMesh::door_polys`] finds.
pub const MAX_DOOR_POLYS: usize = 64;

/// A tiled navmesh and its query object.
pub struct NavMesh {
    ptr: NonNull<ffi::MwNavMesh>,
}

// SAFETY: the navmesh and its query object hold no thread-local state, and every method that
// touches the query object takes `&mut self`, so only one thread uses it at a time.
unsafe impl Send for NavMesh {}

impl NavMesh {
    /// An empty navmesh whose tile (0, 0) starts at `origin`, with square tiles of side
    /// `tile_size`, room for `max_tiles` tiles, and `max_nodes` search nodes per query.
    pub fn new(
        origin: [f32; 3],
        tile_size: f32,
        max_tiles: u32,
        max_nodes: u16,
    ) -> Result<NavMesh, Error> {
        let max_tiles = c_int::try_from(max_tiles).map_err(|_| Error::Input("too many tiles"))?;
        // SAFETY: `origin` is three floats; the shim copies them.
        let ptr = unsafe {
            ffi::mw_navmesh_new(
                origin.as_ptr(),
                tile_size,
                max_tiles,
                c_int::from(max_nodes),
            )
        };
        NonNull::new(ptr)
            .map(|ptr| NavMesh { ptr })
            .ok_or(Error::OutOfMemory)
    }

    /// Adds a tile, replacing the one at its place.
    pub fn add_tile(&mut self, tile: TileData) -> Result<(), Error> {
        // SAFETY: the navmesh is live, and `tile` is Detour tile data from mw_build_tile of
        // `tile.len` bytes. On success the navmesh owns it, so it isn't dropped here.
        let code =
            unsafe { ffi::mw_navmesh_add_tile(self.ptr.as_ptr(), tile.ptr.as_ptr(), tile.len) };
        if code == ffi::MW_OK {
            std::mem::forget(tile);
            Ok(())
        } else {
            Err(error(code))
        }
    }

    /// Removes the tile at column `x` and row `z`; false if there is none.
    pub fn remove_tile(&mut self, x: i32, z: i32) -> bool {
        // SAFETY: the navmesh is live and exclusively borrowed.
        unsafe { ffi::mw_navmesh_remove_tile(self.ptr.as_ptr(), x, z) == 1 }
    }

    /// The number of tiles in the navmesh.
    pub fn tile_count(&self) -> usize {
        // SAFETY: the navmesh is live; counting only reads it.
        let n = unsafe { ffi::mw_navmesh_tile_count(self.ptr.as_ptr()) };
        n.max(0) as usize
    }

    /// The navmesh point nearest `pos`, within `extents` of it along each axis.
    pub fn nearest_point(&mut self, pos: [f32; 3], extents: [f32; 3]) -> Option<[f32; 3]> {
        let mut out = [0.0; 3];
        // SAFETY: the navmesh is live and exclusively borrowed; each pointer is three floats.
        let code = unsafe {
            ffi::mw_navmesh_nearest_point(
                self.ptr.as_ptr(),
                pos.as_ptr(),
                extents.as_ptr(),
                out.as_mut_ptr(),
            )
        };
        (code == ffi::MW_OK).then_some(out)
    }

    /// For each passable polygon whose bounds overlap the box at `center` with
    /// `half_extents`, its point closest to `center`; at most [`MAX_NEAR_POLYS`].
    pub fn closest_points(&mut self, center: [f32; 3], half_extents: [f32; 3]) -> Vec<[f32; 3]> {
        let mut out = vec![[0.0f32; 3]; MAX_NEAR_POLYS];
        // SAFETY: the navmesh is live and exclusively borrowed; `center` and `half_extents`
        // are three floats each, and `out` has room for MAX_NEAR_POLYS points of three floats.
        let n = unsafe {
            ffi::mw_navmesh_closest_points(
                self.ptr.as_ptr(),
                center.as_ptr(),
                half_extents.as_ptr(),
                out.as_mut_ptr().cast::<f32>(),
                MAX_NEAR_POLYS as c_int,
            )
        };
        out.truncate(n.clamp(0, MAX_NEAR_POLYS as c_int) as usize);
        out
    }

    /// The doorway polygons whose bounds overlap the box at `center` with `half_extents`,
    /// blocked or not; at most [`MAX_DOOR_POLYS`].
    pub fn door_polys(&mut self, center: [f32; 3], half_extents: [f32; 3]) -> Vec<PolyRef> {
        let mut out = [0u64; MAX_DOOR_POLYS];
        // SAFETY: the navmesh is live and exclusively borrowed; `center` and `half_extents`
        // are three floats each, and `out` has room for MAX_DOOR_POLYS references.
        let n = unsafe {
            ffi::mw_navmesh_door_polys(
                self.ptr.as_ptr(),
                center.as_ptr(),
                half_extents.as_ptr(),
                out.as_mut_ptr(),
                MAX_DOOR_POLYS as c_int,
            )
        };
        out[..n.clamp(0, MAX_DOOR_POLYS as c_int) as usize]
            .iter()
            .map(|&r| PolyRef(r))
            .collect()
    }

    /// Blocks a polygon, so paths and agents' corridors avoid it, or makes it passable again.
    /// False if the polygon is gone.
    pub fn set_blocked(&mut self, poly: PolyRef, blocked: bool) -> bool {
        // SAFETY: the navmesh is live and exclusively borrowed; Detour checks the reference.
        unsafe { ffi::mw_navmesh_set_blocked(self.ptr.as_ptr(), poly.0, c_int::from(blocked)) == 1 }
    }

    /// A path from the navmesh point nearest `start` toward the one nearest `end`, each
    /// looked for within `extents`; `None` if either has no navmesh point.
    pub fn find_path(&mut self, start: [f32; 3], end: [f32; 3], extents: [f32; 3]) -> Option<Path> {
        let mut points = vec![[0.0f32; 3]; MAX_PATH_POINTS];
        let mut count: c_int = 0;
        let mut complete: c_int = 0;
        // SAFETY: the navmesh is live and exclusively borrowed; `start`, `end`, and `extents`
        // are three floats each, and `points` has room for MAX_PATH_POINTS triples.
        let code = unsafe {
            ffi::mw_navmesh_find_path(
                self.ptr.as_ptr(),
                start.as_ptr(),
                end.as_ptr(),
                extents.as_ptr(),
                MAX_PATH_POLYS as c_int,
                points.as_mut_ptr().cast(),
                MAX_PATH_POINTS as c_int,
                &mut count,
                &mut complete,
            )
        };
        if code != ffi::MW_OK {
            return None;
        }
        points.truncate(count.max(0) as usize);
        Some(Path {
            points,
            complete: complete != 0,
        })
    }

    /// The polygons of the tile at column `x` and row `z` and their links to neighbors,
    /// blocked or not; empty if there is no such tile. A link to a tile not in the navmesh
    /// isn't there.
    pub fn tile_graph(&self, x: i32, z: i32) -> TileGraph {
        let mut graph = TileGraph::default();
        // SAFETY: the navmesh is live, and reading a tile only reads it. `graph` outlives the
        // call, and the callbacks below are the only users of the context pointer.
        unsafe {
            ffi::mw_navmesh_tile_graph(
                self.ptr.as_ptr(),
                x,
                z,
                (&raw mut graph).cast(),
                graph_poly,
                graph_edge,
            );
        }
        graph
    }

    /// Adds a crowd agent whose avoidance keeps others `radius` from its center, with a
    /// capsule of `capsule` radius and `height`: an obstacle until it has a path. The navmesh
    /// keeps the agent's radius from walls rounded down to whole cells, and the crowd keeps
    /// the capsule's center and its path's end clear of the rest.
    pub fn add_agent(
        &mut self,
        radius: f32,
        capsule: f32,
        height: f32,
    ) -> Result<AgentSlot, Error> {
        // SAFETY: the navmesh is live and exclusively borrowed.
        let idx = unsafe {
            ffi::mw_agent_add(
                self.ptr.as_ptr(),
                radius,
                capsule,
                height,
                MAX_PATH_POLYS as c_int,
            )
        };
        if idx < 0 {
            Err(Error::OutOfMemory)
        } else {
            Ok(AgentSlot(idx))
        }
    }

    /// Removes an agent; its slot may go to a later one.
    pub fn remove_agent(&mut self, slot: AgentSlot) {
        // SAFETY: the navmesh is live and exclusively borrowed; the shim ignores a slot that
        // holds no agent.
        unsafe { ffi::mw_agent_remove(self.ptr.as_ptr(), slot.0) }
    }

    /// Sets where an agent stands, how it moved since the last update, and the speed it
    /// walks at. False if it has a path and lost it, so the path must be planned again.
    pub fn sync_agent(
        &mut self,
        slot: AgentSlot,
        position: [f32; 3],
        velocity: [f32; 3],
        max_speed: f32,
    ) -> bool {
        // SAFETY: the navmesh is live and exclusively borrowed; both pointers are three
        // floats; the shim ignores a slot that holds no agent.
        unsafe {
            ffi::mw_agent_sync(
                self.ptr.as_ptr(),
                slot.0,
                position.as_ptr(),
                velocity.as_ptr(),
                max_speed,
            ) != 0
        }
    }

    /// Plans an agent's path from the navmesh point nearest `start` toward `target`, each
    /// looked for within `near` of it; a target with none is looked for within `far`, and
    /// the path then isn't complete. `None` if `start` has no navmesh point.
    pub fn plan(
        &mut self,
        slot: AgentSlot,
        start: [f32; 3],
        target: [f32; 3],
        near: [f32; 3],
        far: [f32; 3],
    ) -> Option<Plan> {
        let mut end = [0.0f32; 3];
        let mut complete: c_int = 0;
        // SAFETY: the navmesh is live and exclusively borrowed; every pointer is three floats
        // or one int, and the shim ignores a slot that holds no agent.
        let code = unsafe {
            ffi::mw_agent_plan(
                self.ptr.as_ptr(),
                slot.0,
                start.as_ptr(),
                target.as_ptr(),
                near.as_ptr(),
                far.as_ptr(),
                MAX_PATH_POLYS as c_int,
                end.as_mut_ptr(),
                &mut complete,
            )
        };
        (code == ffi::MW_OK).then_some(Plan {
            end,
            complete: complete != 0,
        })
    }

    /// Drops an agent's path: it is an obstacle again.
    pub fn clear_path(&mut self, slot: AgentSlot) {
        // SAFETY: the navmesh is live and exclusively borrowed; the shim ignores a slot that
        // holds no agent.
        unsafe { ffi::mw_agent_clear_path(self.ptr.as_ptr(), slot.0) }
    }

    /// The first `max` polygons of an agent's path, from the one it stands on; none without a
    /// path.
    pub fn agent_corridor(&mut self, slot: AgentSlot, max: usize) -> Vec<PolyRef> {
        let mut out = vec![0u64; max];
        let max = c_int::try_from(max).unwrap_or(c_int::MAX);
        // SAFETY: the navmesh is live and exclusively borrowed; `out` has room for `max`
        // references, and the shim ignores a slot that holds no agent.
        let n = unsafe { ffi::mw_agent_corridor(self.ptr.as_ptr(), slot.0, out.as_mut_ptr(), max) };
        out.truncate(n.clamp(0, max) as usize);
        out.into_iter().map(PolyRef).collect()
    }

    /// The corners of an agent's path from where it stands, at most `max`; none without a
    /// path.
    pub fn agent_corners(&mut self, slot: AgentSlot, max: usize) -> Vec<[f32; 3]> {
        let mut out = vec![[0.0f32; 3]; max];
        let max = c_int::try_from(max).unwrap_or(c_int::MAX);
        // SAFETY: the navmesh is live and exclusively borrowed; `out` has room for `max`
        // triples, and the shim ignores a slot that holds no agent.
        let n = unsafe {
            ffi::mw_agent_corners(self.ptr.as_ptr(), slot.0, out.as_mut_ptr().cast(), max)
        };
        out.truncate(n.clamp(0, max) as usize);
        out
    }

    /// Makes an agent steer toward `via` before its path's next corners, until it is within
    /// its capsule's radius of it or has it behind; `None` drops it. A new path drops it too.
    pub fn set_via(&mut self, slot: AgentSlot, via: Option<[f32; 3]>) {
        let ptr = via.as_ref().map_or(std::ptr::null(), |v| v.as_ptr());
        // SAFETY: the navmesh is live and exclusively borrowed; `ptr` is null or three floats,
        // and the shim ignores a slot that holds no agent.
        unsafe { ffi::mw_agent_set_via(self.ptr.as_ptr(), slot.0, ptr) }
    }

    /// Whether the straight line from the navmesh point nearest `from`, within `extents`, to
    /// `to` stays on the navmesh, and a capsule of `capsule` radius fits at `to`.
    pub fn clear(&mut self, from: [f32; 3], to: [f32; 3], extents: [f32; 3], capsule: f32) -> bool {
        // SAFETY: the navmesh is live and exclusively borrowed; `from`, `to`, and `extents`
        // are three floats each.
        unsafe {
            ffi::mw_navmesh_clear(
                self.ptr.as_ptr(),
                from.as_ptr(),
                to.as_ptr(),
                extents.as_ptr(),
                capsule,
            ) != 0
        }
    }

    /// Which of `points`, each looked for within `point_extents`, lie on polygons reachable
    /// along the navmesh within `radius` of the navmesh point nearest `from`, looked for
    /// within `extents`; all false if `from` has none.
    pub fn reachable(
        &mut self,
        from: [f32; 3],
        extents: [f32; 3],
        radius: f32,
        points: &[[f32; 3]],
        point_extents: [f32; 3],
    ) -> Vec<bool> {
        let mut out = vec![0u8; points.len()];
        let n = c_int::try_from(points.len()).unwrap_or(c_int::MAX);
        // SAFETY: the navmesh is live and exclusively borrowed; `from`, `extents`, and
        // `point_extents` are three floats each, `points` holds `n` triples, and `out` has
        // room for `n` flags.
        unsafe {
            ffi::mw_navmesh_reachable(
                self.ptr.as_ptr(),
                from.as_ptr(),
                extents.as_ptr(),
                radius,
                points.as_ptr().cast(),
                n,
                point_extents.as_ptr(),
                out.as_mut_ptr(),
            );
        }
        out.into_iter().map(|f| f != 0).collect()
    }

    /// Whether every polygon of an agent's path is still in the navmesh and passable; true
    /// without a path.
    pub fn path_valid(&mut self, slot: AgentSlot) -> bool {
        // SAFETY: the navmesh is live and exclusively borrowed; the shim ignores a slot that
        // holds no agent.
        unsafe { ffi::mw_agent_path_valid(self.ptr.as_ptr(), slot.0) != 0 }
    }

    /// Steers the agents of `order`, in that order, whose flag is set and that have a path:
    /// each gets a velocity along its path that avoids the other agents and the navmesh's
    /// edges. The others are obstacles at their current velocity.
    pub fn steer(&mut self, order: &[(AgentSlot, bool)], dt: f32, avoidance: &Avoidance) {
        let slots: Vec<c_int> = order.iter().map(|(s, _)| s.0).collect();
        let steered: Vec<c_int> = order.iter().map(|&(_, s)| c_int::from(s)).collect();
        let n = c_int::try_from(slots.len()).unwrap_or(c_int::MAX);
        // SAFETY: the navmesh is live and exclusively borrowed; `slots` and `steered` hold `n`
        // ints each, and `avoidance` is a `#[repr(C)]` mirror of the shim's struct.
        unsafe {
            ffi::mw_crowd_update(
                self.ptr.as_ptr(),
                slots.as_ptr(),
                steered.as_ptr(),
                n,
                dt,
                avoidance,
            );
        }
    }

    /// The link an agent crosses: [`Self::steer`] hands a steered agent that comes within its
    /// avoidance radius of the start of a link on its path to the link, moves its path on past
    /// the link's end, and steers it no more until [`Self::finish_link`].
    pub fn agent_link(&mut self, slot: AgentSlot) -> Option<Crossing> {
        let mut id: c_uint = 0;
        let mut from = [0.0f32; 3];
        let mut to = [0.0f32; 3];
        // SAFETY: the navmesh is live and exclusively borrowed; `id` is one uint, `from` and
        // `to` three floats each, and the shim ignores a slot that holds no agent.
        let on = unsafe {
            ffi::mw_agent_link(
                self.ptr.as_ptr(),
                slot.0,
                &mut id,
                from.as_mut_ptr(),
                to.as_mut_ptr(),
            )
        };
        (on != 0).then_some(Crossing { id, from, to })
    }

    /// Ends an agent's crossing of a link: [`Self::steer`] steers it along the rest of its
    /// path again, from where it stands.
    pub fn finish_link(&mut self, slot: AgentSlot) {
        // SAFETY: the navmesh is live and exclusively borrowed; the shim ignores a slot that
        // holds no agent.
        unsafe { ffi::mw_agent_link_done(self.ptr.as_ptr(), slot.0) }
    }

    /// The velocity the last [`Self::steer`] gave an agent: its new one if steered, its
    /// current one otherwise.
    pub fn agent_velocity(&mut self, slot: AgentSlot) -> [f32; 3] {
        let mut out = [0.0f32; 3];
        // SAFETY: the navmesh is live and exclusively borrowed; `out` is three floats.
        unsafe { ffi::mw_agent_velocity(self.ptr.as_ptr(), slot.0, out.as_mut_ptr()) };
        out
    }
}

impl Drop for NavMesh {
    fn drop(&mut self) {
        // SAFETY: the pointer came from mw_navmesh_new and is freed only here.
        unsafe { ffi::mw_navmesh_free(self.ptr.as_ptr()) }
    }
}

fn error(code: c_int) -> Error {
    match code {
        ffi::MW_OUT_OF_MEMORY => Error::OutOfMemory,
        ffi::MW_HEIGHTFIELD => Error::Build("the heightfield"),
        ffi::MW_RASTERIZE => Error::Build("rasterizing"),
        ffi::MW_COMPACT => Error::Build("the compact heightfield"),
        ffi::MW_REGIONS => Error::Build("regions"),
        ffi::MW_CONTOURS => Error::Build("contours"),
        ffi::MW_POLY_MESH => Error::Build("the polygon mesh"),
        ffi::MW_DETAIL_MESH => Error::Build("the detail mesh"),
        ffi::MW_TOO_MANY_VERTICES => Error::TooManyVertices,
        ffi::MW_TILE_DATA => Error::Build("the tile data"),
        _ => Error::NavMesh,
    }
}

mod ffi {
    use super::{Avoidance, TileConfig};
    use std::ffi::{c_float, c_int, c_uchar, c_uint};

    pub const MW_OK: c_int = 0;
    pub const MW_EMPTY: c_int = 1;
    pub const MW_OUT_OF_MEMORY: c_int = -1;
    pub const MW_HEIGHTFIELD: c_int = -2;
    pub const MW_RASTERIZE: c_int = -3;
    pub const MW_COMPACT: c_int = -4;
    pub const MW_REGIONS: c_int = -5;
    pub const MW_CONTOURS: c_int = -6;
    pub const MW_POLY_MESH: c_int = -7;
    pub const MW_DETAIL_MESH: c_int = -8;
    pub const MW_TOO_MANY_VERTICES: c_int = -9;
    pub const MW_TILE_DATA: c_int = -10;

    #[repr(C)]
    pub struct MwVolume {
        pub xz: *const c_float,
        pub count: c_int,
        pub min_y: c_float,
        pub max_y: c_float,
    }

    #[repr(C)]
    pub struct MwLink {
        pub start: [c_float; 3],
        pub end: [c_float; 3],
        pub reach: c_float,
        pub bidirectional: c_int,
        pub id: c_uint,
    }

    /// The shim's navmesh: opaque.
    #[repr(C)]
    pub struct MwNavMesh {
        _private: [u8; 0],
    }

    unsafe extern "C" {
        pub fn mw_build_tile(
            config: *const TileConfig,
            verts: *const c_float,
            nverts: c_int,
            tris: *const c_int,
            ntris: c_int,
            volumes: *const MwVolume,
            nvolumes: c_int,
            doors: *const MwVolume,
            ndoors: c_int,
            links: *const MwLink,
            nlinks: c_int,
            out_data: *mut *mut c_uchar,
            out_size: *mut c_int,
        ) -> c_int;
        pub fn mw_free_tile_data(data: *mut c_uchar);
        pub fn mw_copy_tile_data(data: *const c_uchar, size: c_int) -> *mut c_uchar;
        pub fn mw_navmesh_new(
            origin: *const c_float,
            tile_size: c_float,
            max_tiles: c_int,
            max_nodes: c_int,
        ) -> *mut MwNavMesh;
        pub fn mw_navmesh_free(nav: *mut MwNavMesh);
        pub fn mw_navmesh_add_tile(nav: *mut MwNavMesh, data: *mut c_uchar, size: c_int) -> c_int;
        pub fn mw_navmesh_remove_tile(nav: *mut MwNavMesh, x: c_int, z: c_int) -> c_int;
        pub fn mw_navmesh_tile_count(nav: *const MwNavMesh) -> c_int;
        pub fn mw_navmesh_nearest_point(
            nav: *mut MwNavMesh,
            pos: *const c_float,
            extents: *const c_float,
            out: *mut c_float,
        ) -> c_int;
        pub fn mw_navmesh_closest_points(
            nav: *mut MwNavMesh,
            center: *const c_float,
            half: *const c_float,
            out: *mut c_float,
            max: c_int,
        ) -> c_int;
        pub fn mw_navmesh_door_polys(
            nav: *mut MwNavMesh,
            center: *const c_float,
            half: *const c_float,
            out: *mut u64,
            max: c_int,
        ) -> c_int;
        pub fn mw_navmesh_set_blocked(nav: *mut MwNavMesh, poly: u64, blocked: c_int) -> c_int;
        pub fn mw_navmesh_find_path(
            nav: *mut MwNavMesh,
            start: *const c_float,
            end: *const c_float,
            extents: *const c_float,
            max_polys: c_int,
            out_points: *mut c_float,
            max_points: c_int,
            out_count: *mut c_int,
            complete: *mut c_int,
        ) -> c_int;
        pub fn mw_agent_add(
            nav: *mut MwNavMesh,
            radius: c_float,
            capsule: c_float,
            height: c_float,
            max_polys: c_int,
        ) -> c_int;
        pub fn mw_agent_remove(nav: *mut MwNavMesh, idx: c_int);
        pub fn mw_agent_sync(
            nav: *mut MwNavMesh,
            idx: c_int,
            pos: *const c_float,
            vel: *const c_float,
            max_speed: c_float,
        ) -> c_int;
        pub fn mw_agent_plan(
            nav: *mut MwNavMesh,
            idx: c_int,
            start: *const c_float,
            target: *const c_float,
            near: *const c_float,
            far: *const c_float,
            max_polys: c_int,
            out_end: *mut c_float,
            complete: *mut c_int,
        ) -> c_int;
        pub fn mw_agent_clear_path(nav: *mut MwNavMesh, idx: c_int);
        pub fn mw_agent_corridor(
            nav: *mut MwNavMesh,
            idx: c_int,
            out: *mut u64,
            max: c_int,
        ) -> c_int;
        pub fn mw_agent_path_valid(nav: *mut MwNavMesh, idx: c_int) -> c_int;
        pub fn mw_agent_corners(
            nav: *mut MwNavMesh,
            idx: c_int,
            out: *mut c_float,
            max: c_int,
        ) -> c_int;
        pub fn mw_agent_set_via(nav: *mut MwNavMesh, idx: c_int, via: *const c_float);
        pub fn mw_navmesh_reachable(
            nav: *mut MwNavMesh,
            from: *const c_float,
            extents: *const c_float,
            radius: c_float,
            points: *const c_float,
            n: c_int,
            point_extents: *const c_float,
            out: *mut c_uchar,
        ) -> c_int;
        pub fn mw_navmesh_clear(
            nav: *mut MwNavMesh,
            from: *const c_float,
            to: *const c_float,
            extents: *const c_float,
            capsule: c_float,
        ) -> c_int;
        pub fn mw_crowd_update(
            nav: *mut MwNavMesh,
            order: *const c_int,
            steered: *const c_int,
            n: c_int,
            dt: c_float,
            avoidance: *const Avoidance,
        );
        pub fn mw_agent_velocity(nav: *mut MwNavMesh, idx: c_int, out: *mut c_float);
        pub fn mw_agent_link(
            nav: *mut MwNavMesh,
            idx: c_int,
            id: *mut c_uint,
            from: *mut c_float,
            to: *mut c_float,
        ) -> c_int;
        pub fn mw_agent_link_done(nav: *mut MwNavMesh, idx: c_int);
        pub fn mw_navmesh_tile_graph(
            nav: *const MwNavMesh,
            x: c_int,
            z: c_int,
            ctx: *mut std::ffi::c_void,
            on_poly: extern "C" fn(*mut std::ffi::c_void, u64, *const c_float, c_int, c_int),
            on_edge: extern "C" fn(
                *mut std::ffi::c_void,
                u64,
                u64,
                *const c_float,
                *const c_float,
                c_int,
            ),
        ) -> c_int;
    }
}

#[cfg(test)]
mod tests;
