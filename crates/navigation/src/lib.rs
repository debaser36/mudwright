//! The navigation crate, the Recast and Detour wrapper (ADR-0020; ENG-PHYS, Navigation): it
//! builds one navmesh tile from triangles, holds the tiled navmesh, and answers path and point
//! queries. It is the only user of the vendored C++ sources (ENG-ARCH-012), and its types
//! never appear in the physics crate's public API (ENG-PHYS-001).
//!
//! Coordinates are Recast's: y is up, tiles are counted along x and z.

#![forbid(clippy::unwrap_used, clippy::expect_used)]

use std::ffi::{c_int, c_uchar};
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
/// Triangles outside the tile and its border are ignored.
pub fn build_tile(
    config: &TileConfig,
    vertices: &[[f32; 3]],
    triangles: &[[u32; 3]],
    excluded: &[Volume],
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
    if excluded.iter().any(|v| v.outline.len() < 3) {
        return Err(Error::Input("an excluded volume has fewer than 3 corners"));
    }
    let tris: Vec<c_int> = triangles.iter().flatten().map(|&i| i as c_int).collect();
    let volumes: Vec<ffi::MwVolume> = excluded
        .iter()
        .map(|v| ffi::MwVolume {
            xz: v.outline.as_ptr().cast(),
            count: v.outline.len() as c_int,
            min_y: v.min_y,
            max_y: v.max_y,
        })
        .collect();
    let nvolumes = c_int::try_from(volumes.len()).map_err(|_| Error::Input("too many volumes"))?;
    let mut data: *mut c_uchar = std::ptr::null_mut();
    let mut size: c_int = 0;
    // SAFETY: every pointer is valid for the counts passed with it: `vertices` holds `nverts`
    // triples, `tris` 3 × `ntris` indices, all below `nverts` (checked above), and each volume
    // `count` (x, z) pairs, borrowed from `excluded` for the call. The shim writes only `data`
    // and `size`.
    let code = unsafe {
        ffi::mw_build_tile(
            config,
            vertices.as_ptr().cast(),
            nverts,
            tris.as_ptr(),
            ntris,
            volumes.as_ptr(),
            nvolumes,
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

/// A path's corners, from the navmesh point nearest its start.
#[derive(Clone, PartialEq, Debug)]
pub struct Path {
    /// The corners, the first at the start and the last at the end or at the reachable point
    /// closest to it.
    pub points: Vec<[f32; 3]>,
    /// Whether the path reaches the end.
    pub complete: bool,
}

/// The most polygons a path crosses; a longer one ends at the last of them, incomplete.
pub const MAX_PATH_POLYS: usize = 4096;

/// The most corners a path has.
pub const MAX_PATH_POINTS: usize = 1024;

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
    use super::TileConfig;
    use std::ffi::{c_float, c_int, c_uchar};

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
            out_data: *mut *mut c_uchar,
            out_size: *mut c_int,
        ) -> c_int;
        pub fn mw_free_tile_data(data: *mut c_uchar);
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
    }
}

#[cfg(test)]
mod tests;
