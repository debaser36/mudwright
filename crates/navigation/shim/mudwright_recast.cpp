// The C interface of the Recast wrapper crate (ADR-0020): one navmesh tile build, the tiled
// navmesh with its query object, path and point queries, and the crowd's agents with their path
// corridors and velocity-sampling avoidance. Rust sees only these functions, so no C++ type
// crosses the boundary.

#include <algorithm>
#include <cmath>
#include <cstring>
#include <memory>
#include <new>
#include <utility>
#include <vector>

#include "DetourAlloc.h"
#include "DetourCommon.h"
#include "DetourLocalBoundary.h"
#include "DetourNavMesh.h"
#include "DetourNavMeshBuilder.h"
#include "DetourNavMeshQuery.h"
#include "DetourObstacleAvoidance.h"
#include "DetourPathCorridor.h"
#include "Recast.h"

extern "C" {

// Mirrors `TileConfig` in src/lib.rs.
struct MwTileConfig {
    int tile_x;
    int tile_z;
    float bmin[3];
    float bmax[3];
    float cell_size;
    float cell_height;
    int border_cells;
    float agent_height;
    float agent_radius;
    float agent_climb;
    float agent_max_slope_deg;
    float max_edge_len;
    float max_simplification_error;
    int min_region_area;
    int merge_region_area;
    float detail_sample_dist;
    float detail_sample_max_error;
};

// Mirrors `Volume` in src/lib.rs: a convex polygon in the xz plane, between two heights.
struct MwVolume {
    const float* xz;
    int count;
    float min_y;
    float max_y;
};

// Mirrors `MwLink` in src/lib.rs: a navigation link from `start` to `end`, whose ends join
// navmesh polygons within `reach` of them horizontally.
struct MwLink {
    float start[3];
    float end[3];
    float reach;
    int bidirectional;
    unsigned int id;
};

// Results of the shim functions; mirrored in src/lib.rs.
enum {
    MW_OK = 0,
    MW_EMPTY = 1,
    MW_OUT_OF_MEMORY = -1,
    MW_HEIGHTFIELD = -2,
    MW_RASTERIZE = -3,
    MW_COMPACT = -4,
    MW_REGIONS = -5,
    MW_CONTOURS = -6,
    MW_POLY_MESH = -7,
    MW_DETAIL_MESH = -8,
    MW_TOO_MANY_VERTICES = -9,
    MW_TILE_DATA = -10,
    MW_NAVMESH = -11,
    MW_NO_POLYGON = -12,
    MW_PATH = -13,
};

// Polygon flags: every built polygon is walkable, and a door's polygons are blocked while it
// is effectively locked.
static const unsigned short MW_FLAG_WALK = 1;
static const unsigned short MW_FLAG_BLOCKED = 2;
// The area of polygons in a doorway, and of navigation links.
static const unsigned char MW_AREA_DOOR = 1;
static const unsigned char MW_AREA_LINK = 2;

struct HeightfieldDeleter {
    void operator()(rcHeightfield* p) const { rcFreeHeightField(p); }
};
struct CompactDeleter {
    void operator()(rcCompactHeightfield* p) const { rcFreeCompactHeightfield(p); }
};
struct ContourDeleter {
    void operator()(rcContourSet* p) const { rcFreeContourSet(p); }
};
struct PolyMeshDeleter {
    void operator()(rcPolyMesh* p) const { rcFreePolyMesh(p); }
};
struct DetailDeleter {
    void operator()(rcPolyMeshDetail* p) const { rcFreePolyMeshDetail(p); }
};

// Marks the floors in each volume with `area`.
static void mw_mark_volumes(rcContext* ctx, const MwVolume* volumes, int n, unsigned char area,
                            rcCompactHeightfield& chf) {
    std::vector<float> poly;
    for (int v = 0; v < n; ++v) {
        const MwVolume& vol = volumes[v];
        poly.assign((size_t)vol.count * 3, 0.0f);
        for (int i = 0; i < vol.count; ++i) {
            poly[i * 3 + 0] = vol.xz[i * 2 + 0];
            poly[i * 3 + 2] = vol.xz[i * 2 + 1];
        }
        rcMarkConvexPolyArea(ctx, poly.data(), vol.count, vol.min_y, vol.max_y, area, chf);
    }
}

int mw_build_tile(const MwTileConfig* c, const float* verts, int nverts, const int* tris,
                  int ntris, const MwVolume* volumes, int nvolumes, const MwVolume* doors,
                  int ndoors, const MwLink* links, int nlinks, unsigned char** out_data,
                  int* out_size) {
    *out_data = nullptr;
    *out_size = 0;
    if (ntris == 0) {
        return MW_EMPTY;
    }
    rcContext ctx(false);
    rcConfig cfg;
    std::memset(&cfg, 0, sizeof(cfg));
    cfg.cs = c->cell_size;
    cfg.ch = c->cell_height;
    cfg.walkableSlopeAngle = c->agent_max_slope_deg;
    cfg.walkableHeight = (int)std::ceil(c->agent_height / cfg.ch);
    cfg.walkableClimb = (int)std::floor(c->agent_climb / cfg.ch);
    // The radius rounded down to whole cells, so a corridor 1 m wide stays walkable with 0.2 m
    // cells; the crowd keeps agents clear of the rest (see mw_wall_gap).
    cfg.walkableRadius = (int)std::floor(c->agent_radius / cfg.cs);
    cfg.maxEdgeLen = (int)(c->max_edge_len / cfg.cs);
    cfg.maxSimplificationError = c->max_simplification_error;
    cfg.minRegionArea = c->min_region_area;
    cfg.mergeRegionArea = c->merge_region_area;
    cfg.maxVertsPerPoly = 6;
    cfg.tileSize = (int)std::lround((c->bmax[0] - c->bmin[0]) / cfg.cs);
    cfg.borderSize = c->border_cells;
    cfg.width = cfg.tileSize + cfg.borderSize * 2;
    cfg.height = cfg.tileSize + cfg.borderSize * 2;
    cfg.detailSampleDist = c->detail_sample_dist;
    cfg.detailSampleMaxError = c->detail_sample_max_error;
    rcVcopy(cfg.bmin, c->bmin);
    rcVcopy(cfg.bmax, c->bmax);
    const float pad = cfg.borderSize * cfg.cs;
    cfg.bmin[0] -= pad;
    cfg.bmin[2] -= pad;
    cfg.bmax[0] += pad;
    cfg.bmax[2] += pad;

    std::unique_ptr<rcHeightfield, HeightfieldDeleter> solid(rcAllocHeightfield());
    if (!solid) {
        return MW_OUT_OF_MEMORY;
    }
    if (!rcCreateHeightfield(&ctx, *solid, cfg.width, cfg.height, cfg.bmin, cfg.bmax, cfg.cs,
                             cfg.ch)) {
        return MW_HEIGHTFIELD;
    }
    std::vector<unsigned char> areas((size_t)ntris, RC_NULL_AREA);
    rcMarkWalkableTriangles(&ctx, cfg.walkableSlopeAngle, verts, nverts, tris, ntris,
                            areas.data());
    if (!rcRasterizeTriangles(&ctx, verts, nverts, tris, areas.data(), ntris, *solid,
                              cfg.walkableClimb)) {
        return MW_RASTERIZE;
    }
    rcFilterLowHangingWalkableObstacles(&ctx, cfg.walkableClimb, *solid);
    rcFilterLedgeSpans(&ctx, cfg.walkableHeight, cfg.walkableClimb, *solid);
    rcFilterWalkableLowHeightSpans(&ctx, cfg.walkableHeight, *solid);

    std::unique_ptr<rcCompactHeightfield, CompactDeleter> chf(rcAllocCompactHeightfield());
    if (!chf) {
        return MW_OUT_OF_MEMORY;
    }
    if (!rcBuildCompactHeightfield(&ctx, cfg.walkableHeight, cfg.walkableClimb, *solid, *chf)) {
        return MW_COMPACT;
    }
    solid.reset();
    if (!rcErodeWalkableArea(&ctx, cfg.walkableRadius, *chf)) {
        return MW_COMPACT;
    }
    // Doorways get polygons of their own, since regions never span two areas; excluded
    // volumes, such as deep water, then leave the navmesh.
    mw_mark_volumes(&ctx, doors, ndoors, MW_AREA_DOOR, *chf);
    mw_mark_volumes(&ctx, volumes, nvolumes, RC_NULL_AREA, *chf);
    if (!rcBuildDistanceField(&ctx, *chf)) {
        return MW_REGIONS;
    }
    if (!rcBuildRegions(&ctx, *chf, cfg.borderSize, cfg.minRegionArea, cfg.mergeRegionArea)) {
        return MW_REGIONS;
    }
    std::unique_ptr<rcContourSet, ContourDeleter> cset(rcAllocContourSet());
    if (!cset) {
        return MW_OUT_OF_MEMORY;
    }
    if (!rcBuildContours(&ctx, *chf, cfg.maxSimplificationError, cfg.maxEdgeLen, *cset)) {
        return MW_CONTOURS;
    }
    if (cset->nconts == 0) {
        return MW_EMPTY;
    }
    std::unique_ptr<rcPolyMesh, PolyMeshDeleter> pmesh(rcAllocPolyMesh());
    if (!pmesh) {
        return MW_OUT_OF_MEMORY;
    }
    if (!rcBuildPolyMesh(&ctx, *cset, cfg.maxVertsPerPoly, *pmesh)) {
        return MW_POLY_MESH;
    }
    std::unique_ptr<rcPolyMeshDetail, DetailDeleter> dmesh(rcAllocPolyMeshDetail());
    if (!dmesh) {
        return MW_OUT_OF_MEMORY;
    }
    if (!rcBuildPolyMeshDetail(&ctx, *pmesh, *chf, cfg.detailSampleDist,
                               cfg.detailSampleMaxError, *dmesh)) {
        return MW_DETAIL_MESH;
    }
    if (pmesh->npolys == 0) {
        return MW_EMPTY;
    }
    if (pmesh->nverts >= 0xffff) {
        return MW_TOO_MANY_VERTICES;
    }
    for (int i = 0; i < pmesh->npolys; ++i) {
        const unsigned char area = pmesh->areas[i];
        pmesh->flags[i] = area == RC_WALKABLE_AREA || area == MW_AREA_DOOR ? MW_FLAG_WALK : 0;
    }

    dtNavMeshCreateParams params;
    std::memset(&params, 0, sizeof(params));
    params.verts = pmesh->verts;
    params.vertCount = pmesh->nverts;
    params.polys = pmesh->polys;
    params.polyAreas = pmesh->areas;
    params.polyFlags = pmesh->flags;
    params.polyCount = pmesh->npolys;
    params.nvp = pmesh->nvp;
    params.detailMeshes = dmesh->meshes;
    params.detailVerts = dmesh->verts;
    params.detailVertsCount = dmesh->nverts;
    params.detailTris = dmesh->tris;
    params.detailTriCount = dmesh->ntris;
    params.walkableHeight = c->agent_height;
    // What the navmesh keeps from walls, which the crowd reads back.
    params.walkableRadius = (float)cfg.walkableRadius * cfg.cs;
    params.walkableClimb = c->agent_climb;
    params.tileX = c->tile_x;
    params.tileY = c->tile_z;
    params.tileLayer = 0;
    rcVcopy(params.bmin, pmesh->bmin);
    rcVcopy(params.bmax, pmesh->bmax);
    params.cs = cfg.cs;
    params.ch = cfg.ch;
    params.buildBvTree = true;
    // Navigation links. Detour keeps those whose start lies in the tile, and joins each end
    // to a polygon within its reach once that polygon's tile is in the navmesh.
    std::vector<float> link_verts((size_t)nlinks * 6);
    std::vector<float> link_reach((size_t)nlinks);
    std::vector<unsigned short> link_flags((size_t)nlinks, MW_FLAG_WALK);
    std::vector<unsigned char> link_areas((size_t)nlinks, MW_AREA_LINK);
    std::vector<unsigned char> link_dirs((size_t)nlinks);
    std::vector<unsigned int> link_ids((size_t)nlinks);
    for (int i = 0; i < nlinks; ++i) {
        rcVcopy(&link_verts[(size_t)i * 6], links[i].start);
        rcVcopy(&link_verts[(size_t)i * 6 + 3], links[i].end);
        link_reach[(size_t)i] = links[i].reach;
        link_dirs[(size_t)i] = links[i].bidirectional ? DT_OFFMESH_CON_BIDIR : 0;
        link_ids[(size_t)i] = links[i].id;
    }
    if (nlinks > 0) {
        params.offMeshConVerts = link_verts.data();
        params.offMeshConRad = link_reach.data();
        params.offMeshConFlags = link_flags.data();
        params.offMeshConAreas = link_areas.data();
        params.offMeshConDir = link_dirs.data();
        params.offMeshConUserID = link_ids.data();
        params.offMeshConCount = nlinks;
    }
    if (!dtCreateNavMeshData(&params, out_data, out_size)) {
        return MW_TILE_DATA;
    }
    return MW_OK;
}

void mw_free_tile_data(unsigned char* data) { dtFree(data); }

// A copy of `size` bytes of tile data in Detour's allocator, so a navmesh can take it; null
// if the allocation fails.
unsigned char* mw_copy_tile_data(const unsigned char* data, int size) {
    if (size <= 0) {
        return nullptr;
    }
    unsigned char* out = static_cast<unsigned char*>(dtAlloc(size, DT_ALLOC_PERM));
    if (out) {
        std::memcpy(out, data, static_cast<size_t>(size));
    }
    return out;
}

// The most path corners an agent steers by, and the most neighbors and navmesh edges its
// avoidance sees. DetourCrowd sees 6 neighbors, which in a group are all its own members, so
// an oncoming group shows up only at contact.
static const int MW_MAX_CORNERS = 4;
static const int MW_MAX_NEIGHBOURS = 16;
static const int MW_MAX_SEGMENTS = 8;

// One crowd agent: a character the crowd sees, and steers while it has a path.
struct MwAgent {
    bool active = false;
    bool has_path = false;
    bool steered = false;
    // Within slowing distance of its path's end, which is in sight: the navmesh edges the end
    // lies on no longer count as obstacles, or they would hold it back forever.
    bool near_end = false;
    // Steering toward `via` before the path's next corners, to pass a blocker.
    bool has_via = false;
    // Crossing a navigation link, by its kind's movement: the crowd doesn't steer it, and its
    // path goes on past the link's end.
    bool on_link = false;
    unsigned int link_id = 0;
    float link_from[3] = {0.0f, 0.0f, 0.0f};
    float link_to[3] = {0.0f, 0.0f, 0.0f};
    dtPathCorridor corridor;
    dtLocalBoundary boundary;
    float radius = 0.0f;
    float capsule = 0.0f;
    float height = 0.0f;
    float via[3] = {0.0f, 0.0f, 0.0f};
    float max_speed = 0.0f;
    float pos[3] = {0.0f, 0.0f, 0.0f};
    float vel[3] = {0.0f, 0.0f, 0.0f};
    float dvel[3] = {0.0f, 0.0f, 0.0f};
    float nvel[3] = {0.0f, 0.0f, 0.0f};
    float corners[MW_MAX_CORNERS * 3] = {};
    unsigned char corner_flags[MW_MAX_CORNERS] = {};
    dtPolyRef corner_polys[MW_MAX_CORNERS] = {};
    int ncorners = 0;
    // The leg it walks: from where it stood when its next corner became the one it steers to,
    // to that corner. Pushed off it, as by avoidance, it steers back onto it.
    bool has_leg = false;
    float leg_from[3] = {0.0f, 0.0f, 0.0f};
    float leg_to[3] = {0.0f, 0.0f, 0.0f};
    // Keeping right: it saw an oncoming agent in the last update. How far right of its leg it
    // walks, up to MW_LANE, which a new leg keeps; and whether its desired velocity aims at its
    // lane, MW_LANE right of its leg, in this update.
    bool keeping_right = false;
    float lane = 0.0f;
    bool in_lane = false;
    // The standing agent it steers past, only compared, never followed: one removed meanwhile
    // just ends it. On which side: 1 its right, -1 its left.
    const MwAgent* passing = nullptr;
    float pass_side = 0.0f;
};

// The navmesh, its one query object, and the crowd's agents and avoidance query, used only by
// the thread that owns the navmesh.
struct MwNavMesh {
    dtNavMesh* mesh;
    dtNavMeshQuery* query;
    // Walkable polygons that aren't blocked; and every polygon.
    dtQueryFilter filter;
    dtQueryFilter all;
    dtObstacleAvoidanceQuery* avoidance;
    std::vector<std::unique_ptr<MwAgent>> agents;
};

MwNavMesh* mw_navmesh_new(const float* origin, float tile_size, int max_tiles, int max_nodes) {
    MwNavMesh* nav = new (std::nothrow) MwNavMesh();
    if (!nav) {
        return nullptr;
    }
    nav->mesh = dtAllocNavMesh();
    nav->query = dtAllocNavMeshQuery();
    nav->avoidance = dtAllocObstacleAvoidanceQuery();
    dtNavMeshParams params;
    std::memset(&params, 0, sizeof(params));
    rcVcopy(params.orig, origin);
    params.tileWidth = tile_size;
    params.tileHeight = tile_size;
    params.maxTiles = max_tiles;
    params.maxPolys = 1 << DT_POLY_BITS;
    if (!nav->mesh || !nav->query || !nav->avoidance ||
        dtStatusFailed(nav->mesh->init(&params)) ||
        dtStatusFailed(nav->query->init(nav->mesh, max_nodes)) ||
        !nav->avoidance->init(MW_MAX_NEIGHBOURS, MW_MAX_SEGMENTS)) {
        dtFreeObstacleAvoidanceQuery(nav->avoidance);
        dtFreeNavMeshQuery(nav->query);
        dtFreeNavMesh(nav->mesh);
        delete nav;
        return nullptr;
    }
    nav->filter.setIncludeFlags(MW_FLAG_WALK);
    nav->filter.setExcludeFlags(MW_FLAG_BLOCKED);
    nav->all.setIncludeFlags(0xffff);
    nav->all.setExcludeFlags(0);
    return nav;
}

void mw_navmesh_free(MwNavMesh* nav) {
    if (!nav) {
        return;
    }
    dtFreeObstacleAvoidanceQuery(nav->avoidance);
    dtFreeNavMeshQuery(nav->query);
    dtFreeNavMesh(nav->mesh);
    delete nav;
}

int mw_navmesh_remove_tile(MwNavMesh* nav, int x, int z) {
    dtTileRef ref = nav->mesh->getTileRefAt(x, z, 0);
    if (!ref) {
        return 0;
    }
    nav->mesh->removeTile(ref, nullptr, nullptr);
    return 1;
}

// Adds a tile, replacing the one at its place. On success the navmesh owns `data`.
int mw_navmesh_add_tile(MwNavMesh* nav, unsigned char* data, int size) {
    const dtMeshHeader* header = (const dtMeshHeader*)data;
    mw_navmesh_remove_tile(nav, header->x, header->y);
    if (dtStatusFailed(nav->mesh->addTile(data, size, DT_TILE_FREE_DATA, 0, nullptr))) {
        return MW_NAVMESH;
    }
    return MW_OK;
}

int mw_navmesh_tile_count(const MwNavMesh* nav) {
    int count = 0;
    const dtNavMesh* mesh = nav->mesh;
    for (int i = 0; i < mesh->getMaxTiles(); ++i) {
        const dtMeshTile* tile = mesh->getTile(i);
        if (tile && tile->header) {
            ++count;
        }
    }
    return count;
}

int mw_navmesh_nearest_point(MwNavMesh* nav, const float* pos, const float* extents,
                             float* out) {
    dtPolyRef ref = 0;
    if (dtStatusFailed(nav->query->findNearestPoly(pos, extents, &nav->filter, &ref, out)) ||
        !ref) {
        return MW_NO_POLYGON;
    }
    return MW_OK;
}

// The point closest to `center` of each passable polygon whose bounds overlap the box at
// `center` with `half` extents: at most `max` written to `out`, three floats each; returns how
// many.
int mw_navmesh_closest_points(MwNavMesh* nav, const float* center, const float* half,
                              float* out, int max) {
    std::vector<dtPolyRef> found((size_t)std::max(max, 1));
    int count = 0;
    nav->query->queryPolygons(center, half, &nav->filter, found.data(), &count, max);
    int n = 0;
    for (int i = 0; i < count; ++i) {
        if (dtStatusSucceed(
                nav->query->closestPointOnPoly(found[(size_t)i], center, &out[3 * n], nullptr))) {
            ++n;
        }
    }
    return n;
}

// The doorway polygons whose bounds overlap the box at `center` with `half` extents, blocked
// or not: at most `max` written to `out`; returns how many.
int mw_navmesh_door_polys(MwNavMesh* nav, const float* center, const float* half,
                          unsigned long long* out, int max) {
    std::vector<dtPolyRef> found((size_t)std::max(max, 1));
    int count = 0;
    nav->query->queryPolygons(center, half, &nav->all, found.data(), &count, max);
    int n = 0;
    for (int i = 0; i < count; ++i) {
        unsigned char area = 0;
        if (dtStatusSucceed(nav->mesh->getPolyArea(found[(size_t)i], &area)) &&
            area == MW_AREA_DOOR) {
            out[n++] = (unsigned long long)found[(size_t)i];
        }
    }
    return n;
}

// Blocks a polygon for paths, or makes it passable again. 0 if the polygon is gone.
int mw_navmesh_set_blocked(MwNavMesh* nav, unsigned long long poly, int blocked) {
    const unsigned short flags = blocked ? MW_FLAG_WALK | MW_FLAG_BLOCKED : MW_FLAG_WALK;
    return dtStatusSucceed(nav->mesh->setPolyFlags((dtPolyRef)poly, flags)) ? 1 : 0;
}

// A path's corners from the navmesh point nearest `start` toward the one nearest `end`. If no
// polygon path reaches the end, the corners lead to the reachable point closest to it and
// `complete` is 0.
int mw_navmesh_find_path(MwNavMesh* nav, const float* start, const float* end,
                         const float* extents, int max_polys, float* out_points, int max_points,
                         int* out_count, int* complete) {
    *out_count = 0;
    *complete = 0;
    dtPolyRef start_ref = 0;
    dtPolyRef end_ref = 0;
    float start_pt[3];
    float end_pt[3];
    nav->query->findNearestPoly(start, extents, &nav->filter, &start_ref, start_pt);
    nav->query->findNearestPoly(end, extents, &nav->filter, &end_ref, end_pt);
    if (!start_ref || !end_ref) {
        return MW_NO_POLYGON;
    }
    std::vector<dtPolyRef> polys((size_t)max_polys);
    int npolys = 0;
    dtStatus status = nav->query->findPath(start_ref, end_ref, start_pt, end_pt, &nav->filter,
                                           polys.data(), &npolys, max_polys);
    if (dtStatusFailed(status) || npolys == 0) {
        return MW_PATH;
    }
    float target[3];
    rcVcopy(target, end_pt);
    const bool reached =
        polys[(size_t)npolys - 1] == end_ref && !dtStatusDetail(status, DT_PARTIAL_RESULT);
    if (!reached) {
        nav->query->closestPointOnPoly(polys[(size_t)npolys - 1], end_pt, target, nullptr);
    }
    std::vector<unsigned char> flags((size_t)max_points);
    std::vector<dtPolyRef> refs((size_t)max_points);
    status = nav->query->findStraightPath(start_pt, target, polys.data(), npolys, out_points,
                                          flags.data(), refs.data(), out_count, max_points);
    if (dtStatusFailed(status)) {
        return MW_PATH;
    }
    *complete = reached && !dtStatusDetail(status, DT_BUFFER_TOO_SMALL) ? 1 : 0;
    return MW_OK;
}

// The crowd. DetourCrowd's dtCrowd plans and re-plans paths by itself and moves its agents,
// so the shim runs its own update from the same parts instead: Rust decides when a path is
// planned, and the character controller moves each agent (ENG-PHYS, Local avoidance).

// How far an agent's avoidance looks for neighbors and navmesh edges, and how far ahead a
// path is shortened by visibility, in agent radii, as DetourCrowd's sample uses them.
static const float MW_QUERY_RADII = 12.0f;
static const float MW_OPTIMIZE_RADII = 30.0f;
// How far the corridor may lie from the agent before its path counts as lost, in meters.
static const float MW_OFF_PATH = 1.0f;
// How close to a navmesh edge a path's end lies on it, squared, in square meters.
static const float MW_AT_EDGE = 0.05f * 0.05f;
// How far outside a turn an agent aims at most as it anticipates it, in meters. DetourCrowd aims
// half its distance to the corner outside, which swings a long leg far off its path; capped,
// a walked path stays within a few meters of its route (ENG-PHYS-032).
static const float MW_ANTICIPATE = 1.0f;
// How far ahead along its leg an agent aims while the leg's corner is further away, in meters:
// pushed off the leg, it steers back onto it rather than straight for the corner, so it doesn't
// drift from its route (ENG-PHYS-032).
static const float MW_LOOKAHEAD = 2.0f;
// How far right of its leg an agent keeping right walks, in meters: a lane of its own beside the
// oncoming one, which the next leg keeps, so an agent whose path runs along the far side of a
// street crosses to its right half. Within 1.5 m, its walked path stays near its route
// (ENG-PHYS-032).
static const float MW_LANE = 1.5f;

static MwAgent* mw_agent(MwNavMesh* nav, int idx) {
    if (idx < 0 || (size_t)idx >= nav->agents.size() || !nav->agents[(size_t)idx]->active) {
        return nullptr;
    }
    return nav->agents[(size_t)idx].get();
}

// How far inside the navmesh's edges an agent's capsule center stays: the navmesh keeps its
// radius from walls rounded down to whole cells, and the capsule needs the rest.
static float mw_wall_gap(const MwNavMesh* nav, const MwAgent* a, dtPolyRef poly) {
    const dtMeshTile* tile = nullptr;
    const dtPoly* p = nullptr;
    if (dtStatusFailed(nav->mesh->getTileAndPolyByRef(poly, &tile, &p)) || !tile->header) {
        return 0.0f;
    }
    return std::max(a->capsule - tile->header->walkableRadius, 0.0f);
}

// How far beyond the wall gap a path's end lies, so the capsule reaches it.
static const float MW_END_MARGIN = 0.02f;

// Moves the end of an agent's path away from the navmesh's edges until its capsule fits there,
// along the navmesh, toward the end's polygon's center first if it lies on an edge.
static void mw_end_clear_of_walls(MwNavMesh* nav, MwAgent* a) {
    for (int i = 0; i < 3; ++i) {
        const dtPolyRef last = a->corridor.getLastPoly();
        const float gap = mw_wall_gap(nav, a, last);
        if (gap <= 0.0f) {
            return;
        }
        const dtMeshTile* tile = nullptr;
        const dtPoly* poly = nullptr;
        if (dtStatusFailed(nav->mesh->getTileAndPolyByRef(last, &tile, &poly))) {
            return;
        }
        float center[3] = {0.0f, 0.0f, 0.0f};
        for (int k = 0; k < poly->vertCount; ++k) {
            dtVadd(center, center, &tile->verts[poly->verts[k] * 3]);
        }
        dtVscale(center, center, 1.0f / (float)poly->vertCount);
        float from[3];
        dtVcopy(from, a->corridor.getTarget());
        const float to_center = dtVdist2D(from, center);
        if (to_center > 1e-4f) {
            dtVlerp(from, from, center, std::min(0.01f / to_center, 1.0f));
        }
        const float want = gap + MW_END_MARGIN;
        float dist = 0.0f;
        float hit[3];
        float normal[3];
        if (dtStatusFailed(nav->query->findDistanceToWall(last, from, want, &nav->filter, &dist,
                                                          hit, normal)) ||
            dist >= want || !std::isfinite(normal[0]) || !std::isfinite(normal[2])) {
            return;
        }
        float to[3];
        dtVmad(to, from, normal, want - dist);
        a->corridor.moveTargetPosition(to, nav->query, &nav->filter);
    }
}

// Adds an agent whose avoidance keeps others `radius` from its center, with a capsule of
// `capsule` radius and `height`, and a corridor of up to `max_polys` polygons; its index, or -1.
int mw_agent_add(MwNavMesh* nav, float radius, float capsule, float height, int max_polys) {
    size_t idx = 0;
    while (idx < nav->agents.size() && nav->agents[idx]->active) {
        ++idx;
    }
    if (idx == nav->agents.size()) {
        std::unique_ptr<MwAgent> agent(new (std::nothrow) MwAgent());
        if (!agent || !agent->corridor.init(max_polys)) {
            return -1;
        }
        nav->agents.push_back(std::move(agent));
    }
    MwAgent* a = nav->agents[idx].get();
    a->active = true;
    a->has_path = false;
    a->steered = false;
    a->has_leg = false;
    a->keeping_right = false;
    a->lane = 0.0f;
    a->passing = nullptr;
    a->has_via = false;
    a->on_link = false;
    a->radius = radius;
    a->capsule = capsule;
    a->height = height;
    a->ncorners = 0;
    a->boundary.reset();
    dtVset(a->vel, 0.0f, 0.0f, 0.0f);
    dtVset(a->dvel, 0.0f, 0.0f, 0.0f);
    dtVset(a->nvel, 0.0f, 0.0f, 0.0f);
    return (int)idx;
}

void mw_agent_remove(MwNavMesh* nav, int idx) {
    if (MwAgent* a = mw_agent(nav, idx)) {
        a->active = false;
        a->has_path = false;
        a->on_link = false;
    }
}

// Sets where the agent stands and how it moved since the last update. Returns 0 if it has a
// path and lost it: its corridor can't follow it there. While it crosses a link, its corridor
// waits at the link's end.
int mw_agent_sync(MwNavMesh* nav, int idx, const float* pos, const float* vel, float max_speed) {
    MwAgent* a = mw_agent(nav, idx);
    if (!a) {
        return 1;
    }
    dtVcopy(a->pos, pos);
    dtVset(a->vel, vel[0], 0.0f, vel[2]);
    a->max_speed = max_speed;
    if (!a->has_path || a->on_link) {
        return 1;
    }
    if (!a->corridor.movePosition(pos, nav->query, &nav->filter)) {
        return 0;
    }
    return dtVdist2DSqr(a->corridor.getPos(), pos) <= MW_OFF_PATH * MW_OFF_PATH ? 1 : 0;
}

// Plans the agent's path from the navmesh point nearest `start`, within `near`, toward
// `target`. A target with no navmesh point within `near` is looked for within `far`, and the
// path then never counts as complete. A path that doesn't reach the target leads to the
// reachable point closest to it in a straight line. Writes where the path ends to `out_end`.
int mw_agent_plan(MwNavMesh* nav, int idx, const float* start, const float* target,
                  const float* near, const float* far, int max_polys, float* out_end,
                  int* complete) {
    *complete = 0;
    MwAgent* a = mw_agent(nav, idx);
    if (!a) {
        return MW_NO_POLYGON;
    }
    a->has_leg = false;
    a->has_path = false;
    a->on_link = false;
    a->ncorners = 0;
    dtPolyRef start_ref = 0;
    float start_pt[3];
    nav->query->findNearestPoly(start, near, &nav->filter, &start_ref, start_pt);
    if (!start_ref) {
        return MW_NO_POLYGON;
    }
    dtPolyRef end_ref = 0;
    float end_pt[3];
    bool exact = true;
    nav->query->findNearestPoly(target, near, &nav->filter, &end_ref, end_pt);
    if (!end_ref) {
        exact = false;
        dtVcopy(end_pt, target);
        nav->query->findNearestPoly(target, far, &nav->filter, &end_ref, end_pt);
    }
    if (!end_ref) {
        end_ref = start_ref;
    }
    std::vector<dtPolyRef> polys((size_t)max_polys);
    int npolys = 0;
    const dtStatus status =
        nav->query->findPath(start_ref, end_ref, start_pt, exact ? end_pt : target,
                             &nav->filter, polys.data(), &npolys, max_polys);
    if (dtStatusFailed(status) || npolys == 0) {
        return MW_PATH;
    }
    const dtPolyRef last = polys[(size_t)npolys - 1];
    const bool reached = exact && last == end_ref && !dtStatusDetail(status, DT_PARTIAL_RESULT);
    float end[3];
    if (reached) {
        dtVcopy(end, end_pt);
    } else {
        // A partial path ends at the polygon whose portal lies closest to the target, which
        // needn't hold the reachable point closest to it: look at every polygon reachable
        // within reach of that, and plan to the closest point on any of them.
        nav->query->closestPointOnPoly(last, target, end, nullptr);
        const float reach = 2.0f * (dtVdist(start_pt, target) + dtVdist(end, target));
        std::vector<dtPolyRef> around((size_t)max_polys);
        int naround = 0;
        nav->query->findPolysAroundCircle(start_ref, start_pt, reach, &nav->filter,
                                          around.data(), nullptr, nullptr, &naround, max_polys);
        dtPolyRef best = last;
        float best_dist = dtVdistSqr(end, target);
        for (int i = 0; i < naround; ++i) {
            float p[3];
            if (dtStatusSucceed(nav->query->closestPointOnPoly(around[(size_t)i], target, p,
                                                               nullptr)) &&
                dtVdistSqr(p, target) < best_dist - 1e-6f) {
                best = around[(size_t)i];
                best_dist = dtVdistSqr(p, target);
                dtVcopy(end, p);
            }
        }
        if (best != last) {
            const dtStatus again = nav->query->findPath(start_ref, best, start_pt, end,
                                                        &nav->filter, polys.data(), &npolys,
                                                        max_polys);
            if (dtStatusFailed(again) || npolys == 0) {
                return MW_PATH;
            }
            nav->query->closestPointOnPoly(polys[(size_t)npolys - 1], target, end, nullptr);
        }
    }
    a->corridor.reset(start_ref, start_pt);
    a->corridor.setCorridor(end, polys.data(), npolys);
    mw_end_clear_of_walls(nav, a);
    a->boundary.reset();
    a->has_path = true;
    a->has_via = false;
    dtVcopy(out_end, a->corridor.getTarget());
    *complete = reached ? 1 : 0;
    return MW_OK;
}

void mw_agent_clear_path(MwNavMesh* nav, int idx) {
    if (MwAgent* a = mw_agent(nav, idx)) {
        a->has_path = false;
        a->lane = 0.0f;
        a->passing = nullptr;
        a->has_via = false;
        a->on_link = false;
        a->ncorners = 0;
    }
}

// The first polygons of the agent's path, from the one it stands on: at most `max` written to
// `out`; returns how many, 0 without a path.
int mw_agent_corridor(MwNavMesh* nav, int idx, unsigned long long* out, int max) {
    MwAgent* a = mw_agent(nav, idx);
    if (!a || !a->has_path) {
        return 0;
    }
    const int n = std::min(a->corridor.getPathCount(), max);
    const dtPolyRef* path = a->corridor.getPath();
    for (int i = 0; i < n; ++i) {
        out[i] = (unsigned long long)path[i];
    }
    return n;
}

// Whether every polygon of the agent's path is still in the navmesh and passable; 1 without
// a path.
int mw_agent_path_valid(MwNavMesh* nav, int idx) {
    MwAgent* a = mw_agent(nav, idx);
    if (!a || !a->has_path) {
        return 1;
    }
    return a->corridor.isValid(a->corridor.getPathCount(), nav->query, &nav->filter) ? 1 : 0;
}

// The crowd's avoidance settings: a `#[repr(C)]` mirror is in src/lib.rs.
struct MwAvoidance {
    float max_acceleration;
    float vel_bias;
    float weight_desired;
    float weight_current;
    float weight_side;
    float weight_impact;
    float horizon;
    int divisions;
    int rings;
    int depth;
};

// The desired velocity of a steered agent: toward its path's next corners, anticipating the
// turn after by at most MW_ANTICIPATE, slowing within two radii of the path's end (DetourCrowd's
// steering). Further than MW_LOOKAHEAD from the next corner, it follows its leg instead.
static void mw_desired_velocity(MwNavMesh* nav, MwAgent* a) {
    a->near_end = false;
    a->in_lane = false;
    const float range = a->radius * MW_QUERY_RADII;
    if (dtVdist2DSqr(a->pos, a->boundary.getCenter()) > dtSqr(range * 0.25f) ||
        !a->boundary.isValid(nav->query, &nav->filter)) {
        a->boundary.update(a->corridor.getFirstPoly(), a->corridor.getPos(), range, nav->query,
                           &nav->filter);
    }
    a->ncorners = a->corridor.findCorners(a->corners, a->corner_flags, a->corner_polys,
                                          MW_MAX_CORNERS, nav->query, &nav->filter);
    if (a->ncorners == 0) {
        dtVset(a->dvel, 0.0f, 0.0f, 0.0f);
        return;
    }
    // A via point, until the agent is within its radius of it or has it behind.
    if (a->has_via) {
        float to_via[3];
        float to_next[3];
        dtVsub(to_via, a->via, a->pos);
        dtVsub(to_next, &a->corners[0], a->via);
        if (dtVdist2D(a->pos, a->via) < a->capsule || dtVdot2D(to_via, to_next) < 0.0f) {
            a->has_via = false;
        }
    }
    const float* p0 = a->has_via ? a->via : &a->corners[0];
    const float* p1 = a->has_via ? &a->corners[0] : &a->corners[std::min(1, a->ncorners - 1) * 3];
    float dir0[3];
    float dir1[3];
    dtVsub(dir0, p0, a->pos);
    dtVsub(dir1, p1, a->pos);
    dir0[1] = 0.0f;
    dir1[1] = 0.0f;
    const float len0 = dtVlen(dir0);
    const float len1 = dtVlen(dir1);
    if (len1 > 0.001f) {
        dtVscale(dir1, dir1, 1.0f / len1);
    }
    const float outside = std::min(len0 * 0.5f, MW_ANTICIPATE);
    float dir[3] = {dir0[0] - dir1[0] * outside, 0.0f, dir0[2] - dir1[2] * outside};
    // A new corner to steer to starts a new leg, from where the agent stands, or as far left of
    // it as it walks right of its leg to keep right, so its lane stays where it was.
    if (!a->has_leg || dtVdist2DSqr(a->leg_to, p0) > 1e-6f) {
        a->has_leg = true;
        dtVcopy(a->leg_from, a->pos);
        dtVcopy(a->leg_to, p0);
        if (len0 > 0.001f) {
            const float right[3] = {-dir0[2] / len0, 0.0f, dir0[0] / len0};
            dtVmad(a->leg_from, a->leg_from, right, -a->lane);
        }
    }
    // Far from the corner, it aims a little ahead along the leg instead.
    float leg[3];
    dtVsub(leg, a->leg_to, a->leg_from);
    leg[1] = 0.0f;
    const float leg_len = dtVlen(leg);
    if (leg_len > 0.001f) {
        dtVscale(leg, leg, 1.0f / leg_len);
        float along[3];
        dtVsub(along, a->pos, a->leg_from);
        const float right[3] = {-leg[2], 0.0f, leg[0]};
        a->lane = dtClamp(dtVdot2D(along, right), 0.0f, MW_LANE);
        const float t = dtClamp(dtVdot2D(along, leg), 0.0f, leg_len);
        if (leg_len - t > MW_LOOKAHEAD) {
            float aim[3];
            dtVmad(aim, a->leg_from, leg, t + MW_LOOKAHEAD);
            // Keeping right, it aims at its lane instead, the leg moved right.
            if (a->keeping_right) {
                dtVmad(aim, aim, right, MW_LANE);
                a->in_lane = true;
            }
            dtVsub(dir, aim, a->pos);
            dir[1] = 0.0f;
        }
    }
    if (dtVlenSqr(dir) > 1e-12f) {
        dtVnormalize(dir);
    }
    const float slow = a->radius * 2.0f;
    float to_goal = slow;
    if (a->corner_flags[a->ncorners - 1] & DT_STRAIGHTPATH_END) {
        to_goal = std::min(dtVdist2D(a->pos, &a->corners[(a->ncorners - 1) * 3]), slow);
        a->near_end = a->ncorners == 1 && to_goal < slow;
    }
    // Slowing to a quarter of its speed at most, so it reaches the end rather than creeping.
    dtVscale(a->dvel, dir, a->max_speed * std::max(to_goal / slow, 0.25f));
    // Shorten the path where the corner after next is in sight.
    a->corridor.optimizePathVisibility(p1, a->radius * MW_OPTIMIZE_RADII, nav->query,
                                       &nav->filter);
}

// Hands a steered agent within its avoidance radius of the start of a navigation link on its
// path to the link's movement: its path moves on past the link, and the crowd stops steering
// it until mw_agent_link_done. Returns whether it did.
static bool mw_enter_link(MwNavMesh* nav, MwAgent* a) {
    if (a->ncorners == 0) {
        return false;
    }
    const int last = a->ncorners - 1;
    if (!(a->corner_flags[last] & DT_STRAIGHTPATH_OFFMESH_CONNECTION) ||
        dtVdist2DSqr(a->pos, &a->corners[last * 3]) > dtSqr(a->radius)) {
        return false;
    }
    const dtPolyRef link = a->corner_polys[last];
    dtPolyRef refs[2];
    float from[3];
    float to[3];
    if (!a->corridor.moveOverOffmeshConnection(link, refs, from, to, nav->query)) {
        return false;
    }
    const dtOffMeshConnection* con = nav->mesh->getOffMeshConnectionByRef(link);
    a->on_link = true;
    a->link_id = con ? con->userId : 0;
    dtVcopy(a->link_from, from);
    dtVcopy(a->link_to, to);
    a->has_via = false;
    a->ncorners = 0;
    a->boundary.reset();
    return true;
}

// How far ahead an oncoming agent makes an agent keep right, in agent radii, and how far
// it turns its desired velocity then, as the tangent of the angle, where it doesn't aim at its
// lane (MW_LANE): near its leg's corner. Keeping right from 10 m away gives a group time to
// form its lane before it meets the other.
static const float MW_ONCOMING_RADII = 25.0f;
static const float MW_KEEP_RIGHT = 0.4f;

// Whether another agent ahead of a steered one comes toward it. Opposite flows that see this
// keep right and pass in two lanes: velocity sampling alone settles each encounter by itself,
// which jams groups in a narrow street.
static bool mw_oncoming(const MwAgent* a, const std::vector<MwAgent*>& agents) {
    const float speed = dtVlen(a->dvel);
    if (speed < 1e-3f) {
        return false;
    }
    const float fwd[3] = {a->dvel[0] / speed, 0.0f, a->dvel[2] / speed};
    const float range = a->radius * MW_ONCOMING_RADII;
    for (const MwAgent* b : agents) {
        float d[3];
        dtVsub(d, b->pos, a->pos);
        const float ahead = dtVdot2D(d, fwd);
        if (b != a && ahead > 0.0f && dtVlen(d) < range && dtVdot2D(b->dvel, fwd) < -0.1f * speed) {
            return true;
        }
    }
    return false;
}

// Turns an agent's desired velocity to its right, keeping its speed.
static void mw_keep_right(MwAgent* a) {
    const float speed = dtVlen(a->dvel);
    if (speed < 1e-3f) {
        return;
    }
    float dir[3] = {(a->dvel[0] - a->dvel[2] * MW_KEEP_RIGHT) / speed, 0.0f,
                    (a->dvel[2] + a->dvel[0] * MW_KEEP_RIGHT) / speed};
    dtVnormalize(dir);
    dtVscale(a->dvel, dir, speed);
}

// Slower than this, in m/s, an agent the crowd doesn't steer stands: an agent heading for it
// steers past it. How far ahead it looks for one, in meters, and the sine of the widest turn
// that steers past one, 60 degrees: one closer in front, which needs a wider turn, blocks it
// instead (ENG-PHYS, Local avoidance).
static const float MW_STANDING_SPEED = 0.1f;
static const float MW_PASS_AHEAD = 4.0f;
static const float MW_PASS_TURN_SIN = 0.8660254f;

// Whether the navmesh leads straight from where the agent stands to `to`.
static bool mw_way_clear(MwNavMesh* nav, MwAgent* a, const float* to) {
    float t = 0.0f;
    float normal[3];
    dtPolyRef path[16];
    int n = 0;
    const dtPolyRef first = a->corridor.getFirstPoly();
    return first &&
           dtStatusSucceed(nav->query->raycast(first, a->corridor.getPos(), to, &nav->filter, &t,
                                               normal, path, &n, 16)) &&
           t > 1.0f;
}

// Turns a steered agent's desired velocity, keeping its speed, past the nearest standing agent
// its way runs into within MW_PASS_AHEAD: along the tangent of that one's avoidance circle, on a
// side where the navmesh leads beside it. While keeping right, it passes on its right;
// otherwise on the side it already leans to, then on that side until it is past. Velocity
// sampling alone settles for standing still in front of one whose circle covers every way
// forward.
static void mw_pass_standing(MwNavMesh* nav, MwAgent* a,
                             const std::vector<std::pair<float, size_t>>& near,
                             const std::vector<MwAgent*>& agents) {
    const float speed = dtVlen(a->dvel);
    if (speed < 1e-3f) {
        a->passing = nullptr;
        return;
    }
    const float u[3] = {a->dvel[0] / speed, 0.0f, a->dvel[2] / speed};
    const MwAgent* best = nullptr;
    float best_along = MW_PASS_AHEAD;
    float best_cross = 0.0f;
    float best_d = 0.0f;
    float best_r = 0.0f;
    float best_w[3] = {0.0f, 0.0f, 0.0f};
    for (const auto& n : near) {
        const MwAgent* b = agents[n.second];
        if (b->steered || std::sqrt(dtVdot2D(b->vel, b->vel)) >= MW_STANDING_SPEED) {
            continue;
        }
        const float w[3] = {b->pos[0] - a->pos[0], 0.0f, b->pos[2] - a->pos[2]};
        const float along = dtVdot2D(w, u);
        const float r = a->radius + b->radius;
        const float cross = w[2] * u[0] - w[0] * u[2];
        const float d = dtVlen(w);
        if (along <= 0.0f || along >= best_along || std::fabs(cross) >= r ||
            d * MW_PASS_TURN_SIN < r) {
            continue;
        }
        best = b;
        best_along = along;
        best_cross = cross;
        best_d = d;
        best_r = r;
        dtVcopy(best_w, w);
    }
    if (!best) {
        a->passing = nullptr;
        return;
    }
    float side = best_cross > 1e-3f ? -1.0f : 1.0f;
    if (a->keeping_right) {
        side = 1.0f;
    } else if (a->passing == best) {
        side = a->pass_side;
    }
    // The other side if the navmesh leads only there.
    const float un[3] = {-u[2], 0.0f, u[0]};
    bool found = false;
    for (int k = 0; k < 2; ++k, side = -side) {
        float beside[3];
        dtVmad(beside, best->pos, un, side * best_r);
        if (mw_way_clear(nav, a, beside)) {
            found = true;
            break;
        }
    }
    if (!found) {
        a->passing = nullptr;
        return;
    }
    a->passing = best;
    a->pass_side = side;
    const float wn[3] = {best_w[0] / best_d, 0.0f, best_w[2] / best_d};
    const float rn[3] = {-wn[2], 0.0f, wn[0]};
    const float s = std::min(best_r / best_d, 1.0f);
    const float c = std::sqrt(1.0f - s * s);
    a->dvel[0] = (wn[0] * c + rn[0] * s * side) * speed;
    a->dvel[2] = (wn[2] * c + rn[2] * s * side) * speed;
}

// Steers the agents in `order` whose `steered` flag is set, in that order: each gets a
// velocity toward its path that avoids the other agents and the navmesh's edges, reached
// from its current velocity within the maximum acceleration over `dt`. The others are
// obstacles moving at their current velocity.
void mw_crowd_update(MwNavMesh* nav, const int* order, const int* steered, int n, float dt,
                     const MwAvoidance* s) {
    std::vector<MwAgent*> agents;
    agents.reserve((size_t)n);
    for (int i = 0; i < n; ++i) {
        MwAgent* a = mw_agent(nav, order[i]);
        if (!a) {
            continue;
        }
        a->steered = steered[i] != 0 && a->has_path && !a->on_link;
        agents.push_back(a);
    }
    for (MwAgent* a : agents) {
        if (a->steered) {
            mw_desired_velocity(nav, a);
        }
        if (a->steered && mw_enter_link(nav, a)) {
            // The link's movement moves it from here on.
            a->steered = false;
            dtVcopy(a->dvel, a->vel);
            dtVset(a->nvel, 0.0f, 0.0f, 0.0f);
        } else if (!a->steered) {
            dtVcopy(a->dvel, a->vel);
            dtVcopy(a->nvel, a->vel);
        }
    }
    dtObstacleAvoidanceParams params;
    params.velBias = s->vel_bias;
    params.weightDesVel = s->weight_desired;
    params.weightCurVel = s->weight_current;
    params.weightSide = s->weight_side;
    params.weightToi = s->weight_impact;
    params.horizTime = s->horizon;
    params.gridSize = 33;
    params.adaptiveDivs = (unsigned char)s->divisions;
    params.adaptiveRings = (unsigned char)s->rings;
    params.adaptiveDepth = (unsigned char)s->depth;
    // Each steered agent's neighbors, nearest first.
    std::vector<std::vector<std::pair<float, size_t>>> near(agents.size());
    for (size_t i = 0; i < agents.size(); ++i) {
        const MwAgent* a = agents[i];
        if (!a->steered) {
            continue;
        }
        const float range = a->radius * MW_QUERY_RADII;
        for (size_t j = 0; j < agents.size(); ++j) {
            const MwAgent* b = agents[j];
            if (b == a || std::fabs(b->pos[1] - a->pos[1]) > (a->height + b->height) * 0.5f) {
                continue;
            }
            const float d = dtVdist2DSqr(a->pos, b->pos);
            if (d < range * range) {
                near[i].emplace_back(d, j);
            }
        }
        std::sort(near[i].begin(), near[i].end());
        if (near[i].size() > (size_t)MW_MAX_NEIGHBOURS) {
            near[i].resize((size_t)MW_MAX_NEIGHBOURS);
        }
    }
    // Keeping right, decided from every agent's desired velocity before any changes: one that
    // aimed at its lane in this update already does. Its desired velocity then steers past
    // standing agents.
    std::vector<char> right(agents.size(), 0);
    for (size_t i = 0; i < agents.size(); ++i) {
        right[i] = agents[i]->steered && mw_oncoming(agents[i], agents);
    }
    for (size_t i = 0; i < agents.size(); ++i) {
        if (right[i] && !agents[i]->in_lane) {
            mw_keep_right(agents[i]);
        }
        agents[i]->keeping_right = right[i] != 0;
    }
    for (size_t i = 0; i < agents.size(); ++i) {
        if (agents[i]->steered) {
            mw_pass_standing(nav, agents[i], near[i], agents);
        }
    }
    for (size_t i = 0; i < agents.size(); ++i) {
        MwAgent* a = agents[i];
        if (!a->steered) {
            continue;
        }
        nav->avoidance->reset();
        // A steered agent behind, not yet touching, avoids this one, not the other way round:
        // otherwise one coming up from behind pushes an agent past its path's end.
        for (const auto& n : near[i]) {
            const MwAgent* b = agents[n.second];
            float d[3];
            dtVsub(d, b->pos, a->pos);
            if (b->steered && dtVdot2D(d, a->dvel) < 0.0f &&
                dtVdist2D(a->pos, b->pos) > a->radius + b->radius) {
                continue;
            }
            nav->avoidance->addCircle(b->pos, b->radius, b->vel, b->dvel);
        }
        // The navmesh's edges, moved inward by the wall gap; an agent already between one
        // and its edge has the edge itself as the obstacle.
        const float gap = mw_wall_gap(nav, a, a->corridor.getFirstPoly());
        for (int k = 0; k < a->boundary.getSegmentCount(); ++k) {
            const float* edge = a->boundary.getSegment(k);
            float seg[6];
            dtVcopy(seg, edge);
            dtVcopy(seg + 3, edge + 3);
            const float dx = edge[3] - edge[0];
            const float dz = edge[5] - edge[2];
            const float len = std::sqrt(dx * dx + dz * dz);
            if (len > 1e-6f) {
                const float in[3] = {dz / len * gap, 0.0f, -dx / len * gap};
                dtVadd(seg, seg, in);
                dtVadd(seg + 3, seg + 3, in);
            }
            if (dtTriArea2D(a->pos, seg, seg + 3) < 0.0f) {
                dtVcopy(seg, edge);
                dtVcopy(seg + 3, edge + 3);
            }
            float t = 0.0f;
            if (dtTriArea2D(a->pos, seg, seg + 3) < 0.0f ||
                (a->near_end &&
                 dtDistancePtSegSqr2D(a->corridor.getTarget(), seg, seg + 3, t) < MW_AT_EDGE)) {
                continue;
            }
            nav->avoidance->addSegment(seg, seg + 3);
        }
        nav->avoidance->sampleVelocityAdaptive(a->pos, a->radius, a->max_speed, a->vel, a->dvel,
                                               a->nvel, &params, nullptr);
        // Never backing away along its own way, only aside: one that retreats from an
        // oncoming agent lets it push it back down a corridor instead of both stopping, which
        // is when one steps aside (ENG-PHYS, Local avoidance).
        const float dlen = dtVlen(a->dvel);
        if (dlen > 1e-3f) {
            const float back = dtVdot2D(a->nvel, a->dvel) / dlen;
            if (back < 0.0f) {
                a->nvel[0] -= a->dvel[0] / dlen * back;
                a->nvel[2] -= a->dvel[2] / dlen * back;
            }
        }
        float dv[3];
        dtVsub(dv, a->nvel, a->vel);
        dv[1] = 0.0f;
        const float limit = s->max_acceleration * dt;
        const float len = dtVlen(dv);
        if (len > limit) {
            dtVscale(dv, dv, limit / len);
        }
        dtVadd(a->nvel, a->vel, dv);
    }
}

// The corners of the agent's path from where it stands, at most `max` written to `out` as
// triples; returns how many, 0 without a path.
int mw_agent_corners(MwNavMesh* nav, int idx, float* out, int max) {
    MwAgent* a = mw_agent(nav, idx);
    if (!a || !a->has_path || max <= 0) {
        return 0;
    }
    std::vector<unsigned char> flags((size_t)max);
    std::vector<dtPolyRef> polys((size_t)max);
    return a->corridor.findCorners(out, flags.data(), polys.data(), max, nav->query,
                                   &nav->filter);
}

// Makes the agent steer toward `via` before the corners of its path, until it is within its
// capsule's radius of it or has it behind; a null `via` drops it.
void mw_agent_set_via(MwNavMesh* nav, int idx, const float* via) {
    MwAgent* a = mw_agent(nav, idx);
    if (!a) {
        return;
    }
    a->has_via = via != nullptr && a->has_path;
    if (a->has_via) {
        dtVcopy(a->via, via);
    }
}

// Whether the straight line from the navmesh point nearest `from`, within `extents`, to `to`
// stays on the navmesh, within the wall gap of an agent with a capsule of `capsule` radius
// at its end.
int mw_navmesh_clear(MwNavMesh* nav, const float* from, const float* to, const float* extents,
                     float capsule) {
    dtPolyRef start = 0;
    float start_pt[3];
    nav->query->findNearestPoly(from, extents, &nav->filter, &start, start_pt);
    if (!start) {
        return 0;
    }
    dtRaycastHit hit;
    std::memset(&hit, 0, sizeof(hit));
    std::vector<dtPolyRef> path(256);
    hit.path = path.data();
    hit.maxPath = (int)path.size();
    if (dtStatusFailed(nav->query->raycast(start, start_pt, to, &nav->filter, 0, &hit)) ||
        hit.t < 1.0f || hit.pathCount == 0) {
        return 0;
    }
    const dtPolyRef last = hit.path[hit.pathCount - 1];
    const dtMeshTile* tile = nullptr;
    const dtPoly* poly = nullptr;
    if (dtStatusFailed(nav->mesh->getTileAndPolyByRef(last, &tile, &poly)) || !tile->header) {
        return 0;
    }
    const float gap = std::max(capsule - tile->header->walkableRadius, 0.0f);
    if (gap <= 0.0f) {
        return 1;
    }
    float dist = 0.0f;
    float wall[3];
    float normal[3];
    if (dtStatusFailed(nav->query->findDistanceToWall(last, to, gap, &nav->filter, &dist, wall,
                                                      normal))) {
        return 0;
    }
    return dist >= gap ? 1 : 0;
}

// Which of `n` points, each looked for within `point_extents`, lie on polygons reachable along
// the navmesh within `radius` of the navmesh point nearest `from`, looked for within
// `extents`: a flag for each written to `out`. Returns 0 if `from` has no navmesh point.
int mw_navmesh_reachable(MwNavMesh* nav, const float* from, const float* extents, float radius,
                         const float* points, int n, const float* point_extents,
                         unsigned char* out) {
    std::fill(out, out + std::max(n, 0), (unsigned char)0);
    dtPolyRef start = 0;
    float start_pt[3];
    nav->query->findNearestPoly(from, extents, &nav->filter, &start, start_pt);
    if (!start) {
        return 0;
    }
    const int max = 4096;
    std::vector<dtPolyRef> around((size_t)max);
    int count = 0;
    nav->query->findPolysAroundCircle(start, start_pt, radius, &nav->filter, around.data(),
                                      nullptr, nullptr, &count, max);
    around.resize((size_t)std::max(count, 0));
    std::sort(around.begin(), around.end());
    for (int i = 0; i < n; ++i) {
        dtPolyRef ref = 0;
        float pt[3];
        nav->query->findNearestPoly(&points[i * 3], point_extents, &nav->filter, &ref, pt);
        out[i] = ref && std::binary_search(around.begin(), around.end(), ref) ? 1 : 0;
    }
    return 1;
}

// The navigation link the agent crosses: its id, and where it starts and ends in the
// direction crossed, written to `from` and `to`. Returns 0 if it crosses none.
int mw_agent_link(MwNavMesh* nav, int idx, unsigned int* id, float* from, float* to) {
    MwAgent* a = mw_agent(nav, idx);
    if (!a || !a->on_link) {
        return 0;
    }
    *id = a->link_id;
    dtVcopy(from, a->link_from);
    dtVcopy(to, a->link_to);
    return 1;
}

// The route graph's view of the navmesh: each polygon of a tile with its corners, and each of
// its links to a neighbor with the portal between them, left and right as seen from the
// polygon, as dtNavMeshQuery's own portal points give them, and the side of the tile a link
// crosses to, which dtNavMeshQuery::findPath keeps a node per (0 within the tile).

typedef void (*MwGraphPoly)(void* ctx, unsigned long long ref, const float* verts, int nverts,
                            int link);
typedef void (*MwGraphEdge)(void* ctx, unsigned long long from, unsigned long long to,
                            const float* left, const float* right, int side);

// The portal from `poly` of `tile` through `link`; false if the neighbor is gone.
static bool mw_portal(const dtNavMesh* mesh, const dtMeshTile* tile, const dtPoly* poly,
                      dtPolyRef from, const dtLink& link, float* left, float* right) {
    const dtMeshTile* to_tile = nullptr;
    const dtPoly* to_poly = nullptr;
    if (dtStatusFailed(mesh->getTileAndPolyByRef(link.ref, &to_tile, &to_poly))) {
        return false;
    }
    // A navigation link's polygon is its two ends: the portal is the end at the neighbor.
    if (poly->getType() == DT_POLYTYPE_OFFMESH_CONNECTION) {
        dtVcopy(left, &tile->verts[poly->verts[link.edge] * 3]);
        dtVcopy(right, left);
        return true;
    }
    if (to_poly->getType() == DT_POLYTYPE_OFFMESH_CONNECTION) {
        for (unsigned int k = to_poly->firstLink; k != DT_NULL_LINK; k = to_tile->links[k].next) {
            const dtLink& back = to_tile->links[k];
            if (back.ref == from) {
                dtVcopy(left, &to_tile->verts[to_poly->verts[back.edge] * 3]);
                dtVcopy(right, left);
                return true;
            }
        }
        return false;
    }
    const float* a = &tile->verts[poly->verts[link.edge] * 3];
    const float* b = &tile->verts[poly->verts[(link.edge + 1) % poly->vertCount] * 3];
    // A link to another tile may cover only part of the edge.
    if (link.side != 0xff && (link.bmin != 0 || link.bmax != 255)) {
        const float s = 1.0f / 255.0f;
        dtVlerp(left, a, b, link.bmin * s);
        dtVlerp(right, a, b, link.bmax * s);
    } else {
        dtVcopy(left, a);
        dtVcopy(right, b);
    }
    return true;
}

// Reports the polygons of the tile at column `x` and row `z`, and their links, blocked or not;
// 0 if there is no such tile.
int mw_navmesh_tile_graph(const MwNavMesh* nav, int x, int z, void* ctx, MwGraphPoly on_poly,
                          MwGraphEdge on_edge) {
    const dtNavMesh* mesh = nav->mesh;
    const dtMeshTile* tile = mesh->getTileAt(x, z, 0);
    if (!tile || !tile->header) {
        return 0;
    }
    const dtPolyRef base = mesh->getPolyRefBase(tile);
    for (int i = 0; i < tile->header->polyCount; ++i) {
        const dtPoly* poly = &tile->polys[i];
        const dtPolyRef ref = base | (dtPolyRef)i;
        float verts[DT_VERTS_PER_POLYGON * 3];
        for (int v = 0; v < poly->vertCount; ++v) {
            dtVcopy(&verts[v * 3], &tile->verts[poly->verts[v] * 3]);
        }
        on_poly(ctx, (unsigned long long)ref, verts, poly->vertCount,
                poly->getType() == DT_POLYTYPE_OFFMESH_CONNECTION ? 1 : 0);
        for (unsigned int l = poly->firstLink; l != DT_NULL_LINK; l = tile->links[l].next) {
            const dtLink& link = tile->links[l];
            float left[3];
            float right[3];
            if (mw_portal(mesh, tile, poly, ref, link, left, right)) {
                const int side = link.side != 0xff ? link.side >> 1 : 0;
                on_edge(ctx, (unsigned long long)ref, (unsigned long long)link.ref, left, right,
                        side);
            }
        }
    }
    return 1;
}

// Ends the agent's crossing of a link: the crowd steers it along the rest of its path again,
// from where it stands.
void mw_agent_link_done(MwNavMesh* nav, int idx) {
    if (MwAgent* a = mw_agent(nav, idx)) {
        a->on_link = false;
    }
}

// The velocity the last update gave the agent: its new one if steered, else its current one.
void mw_agent_velocity(MwNavMesh* nav, int idx, float* out) {
    MwAgent* a = mw_agent(nav, idx);
    if (!a) {
        dtVset(out, 0.0f, 0.0f, 0.0f);
        return;
    }
    dtVcopy(out, a->nvel);
}

}  // extern "C"
