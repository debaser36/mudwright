// The C interface of the Recast wrapper crate (ADR-0020): one navmesh tile build, the tiled
// navmesh with its query object, and path and point queries. Rust sees only these functions,
// so no C++ type crosses the boundary.

#include <cmath>
#include <cstring>
#include <memory>
#include <new>
#include <vector>

#include "DetourAlloc.h"
#include "DetourNavMesh.h"
#include "DetourNavMeshBuilder.h"
#include "DetourNavMeshQuery.h"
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

// Polygon flags: every built polygon is walkable.
static const unsigned short MW_FLAG_WALK = 1;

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

int mw_build_tile(const MwTileConfig* c, const float* verts, int nverts, const int* tris,
                  int ntris, const MwVolume* volumes, int nvolumes, unsigned char** out_data,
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
    cfg.walkableRadius = (int)std::ceil(c->agent_radius / cfg.cs);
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
    // Excluded volumes, such as deep water: their floors leave the navmesh.
    std::vector<float> poly;
    for (int v = 0; v < nvolumes; ++v) {
        const MwVolume& vol = volumes[v];
        poly.assign((size_t)vol.count * 3, 0.0f);
        for (int i = 0; i < vol.count; ++i) {
            poly[i * 3 + 0] = vol.xz[i * 2 + 0];
            poly[i * 3 + 2] = vol.xz[i * 2 + 1];
        }
        rcMarkConvexPolyArea(&ctx, poly.data(), vol.count, vol.min_y, vol.max_y, RC_NULL_AREA,
                             *chf);
    }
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
        pmesh->flags[i] = pmesh->areas[i] == RC_WALKABLE_AREA ? MW_FLAG_WALK : 0;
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
    params.walkableRadius = c->agent_radius;
    params.walkableClimb = c->agent_climb;
    params.tileX = c->tile_x;
    params.tileY = c->tile_z;
    params.tileLayer = 0;
    rcVcopy(params.bmin, pmesh->bmin);
    rcVcopy(params.bmax, pmesh->bmax);
    params.cs = cfg.cs;
    params.ch = cfg.ch;
    params.buildBvTree = true;
    if (!dtCreateNavMeshData(&params, out_data, out_size)) {
        return MW_TILE_DATA;
    }
    return MW_OK;
}

void mw_free_tile_data(unsigned char* data) { dtFree(data); }

// The navmesh and its one query object, used only by the thread that owns the navmesh.
struct MwNavMesh {
    dtNavMesh* mesh;
    dtNavMeshQuery* query;
    dtQueryFilter filter;
};

MwNavMesh* mw_navmesh_new(const float* origin, float tile_size, int max_tiles, int max_nodes) {
    MwNavMesh* nav = new (std::nothrow) MwNavMesh();
    if (!nav) {
        return nullptr;
    }
    nav->mesh = dtAllocNavMesh();
    nav->query = dtAllocNavMeshQuery();
    dtNavMeshParams params;
    std::memset(&params, 0, sizeof(params));
    rcVcopy(params.orig, origin);
    params.tileWidth = tile_size;
    params.tileHeight = tile_size;
    params.maxTiles = max_tiles;
    params.maxPolys = 1 << DT_POLY_BITS;
    if (!nav->mesh || !nav->query || dtStatusFailed(nav->mesh->init(&params)) ||
        dtStatusFailed(nav->query->init(nav->mesh, max_nodes))) {
        dtFreeNavMeshQuery(nav->query);
        dtFreeNavMesh(nav->mesh);
        delete nav;
        return nullptr;
    }
    nav->filter.setIncludeFlags(MW_FLAG_WALK);
    nav->filter.setExcludeFlags(0);
    return nav;
}

void mw_navmesh_free(MwNavMesh* nav) {
    if (!nav) {
        return;
    }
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

}  // extern "C"
